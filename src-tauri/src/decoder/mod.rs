//! Digital voice decoding through an external `dsd-neo` process.
//!
//! The engine feeds 48 kHz NFM discriminator audio (PCM16LE mono) on stdin.
//! dsd-neo writes decoded voice to stdout (s16le, 8 kHz, 2 channels: DMR slot 1/2,
//! only while voice is present) and publishes call metadata over its NDJSON API
//! (`--api`), which [`api`] turns into [`CallInfo`] lists.

pub mod api;
pub mod protocols;

pub use api::{ApiEvent, CallInfo, QualityInfo};
pub use protocols::Protocols;

use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapRb};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::Arc;

/// Rate of the discriminator audio we feed in.
pub const INPUT_RATE: u32 = 48_000;
/// Rate of the decoded voice (after mixing both slots to mono).
pub const OUTPUT_RATE: u32 = 8_000;
/// Discriminator units (1.0 = 5 kHz deviation) -> PCM16. Puts DMR/P25 (~1.9 kHz
/// outer deviation) near +/-10000, the level SDR++/GQRX audio usually reaches.
/// Override with `SDR_PLAY_DSD_SCALE` for experiments.
const DEFAULT_INPUT_SCALE: f32 = 26_000.0;
/// Input queue depth in blocks (~14 ms each). Dropping input breaks sync, so keep it deep.
const INPUT_QUEUE: usize = 256;

fn input_scale() -> f32 {
    std::env::var("SDR_PLAY_DSD_SCALE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_INPUT_SCALE)
}

/// Receives call lists and quality updates from the decoder.
pub type EventSink = Arc<dyn Fn(ApiEvent) + Send + Sync>;

pub struct Decoder {
    child: Child,
    tx: Option<SyncSender<Vec<i16>>>,
    audio: HeapCons<f32>,
    scale: f32,
    dropped: u64,
    activity: Arc<AtomicU64>,
    blocked: Arc<AtomicBool>,
    flag: &'static str,
}

impl Decoder {
    /// `flag`: dsd-neo frame type (see [`Protocols::dsd_flag`]). `allowed`: live
    /// [`Protocols`] bits; calls of other protocols are hidden and muted.
    pub fn spawn(
        exe: &Path,
        flag: &'static str,
        allowed: Arc<AtomicU32>,
        on_event: EventSink,
    ) -> Result<Self, String> {
        let port = free_port()?;
        let mut cmd = Command::new(exe);
        // -ft (DMR + P25 Phase 1/2) locks in ~0.2-0.7 s; -fa hunts every protocol and
        // symbol rate and took 2-5 s per call in measurements. Override for testing
        // with SDR_PLAY_DSD_MODE (e.g. "-fa").
        let mode = std::env::var("SDR_PLAY_DSD_MODE").unwrap_or_else(|_| flag.into());
        cmd.args([
            mode.as_str(),
            "-i",
            "-",
            "-s",
            &INPUT_RATE.to_string(),
            "-o",
            "-",
            "--api",
            &port.to_string(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("cannot start dsd-neo ({}): {e}", exe.display()))?;

        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();

        // stdin writer: bounded queue so a stalled decoder never blocks the SDR thread.
        let (tx, rx) = mpsc::sync_channel::<Vec<i16>>(INPUT_QUEUE);
        spawn("dsd-stdin", move || {
            let mut bytes = Vec::new();
            for block in rx {
                bytes.clear();
                for s in block {
                    bytes.extend_from_slice(&s.to_le_bytes());
                }
                if stdin.write_all(&bytes).is_err() {
                    break;
                }
            }
        })?;

        // stdout reader: s16le stereo frames -> mono f32 ring buffer (2 s).
        let (mut prod, cons) = HeapRb::<f32>::new(OUTPUT_RATE as usize * 2).split();
        spawn("dsd-stdout", move || {
            let mut buf = [0u8; 4096];
            let mut pending: Vec<u8> = Vec::with_capacity(8192);
            let mut mono = Vec::with_capacity(2048);
            loop {
                let n = match stdout.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                pending.extend_from_slice(&buf[..n]);
                let whole = pending.len() / 4 * 4;
                mono.clear();
                for f in pending[..whole].chunks_exact(4) {
                    let l = i16::from_le_bytes([f[0], f[1]]) as f32;
                    let r = i16::from_le_bytes([f[2], f[3]]) as f32;
                    // Idle slot is silent, so summing keeps a single voice at full level.
                    mono.push(((l + r) / 32768.0).clamp(-1.0, 1.0));
                }
                pending.drain(..whole);
                prod.push_slice(&mono);
            }
        })?;

        // stderr: drain so dsd-neo never blocks on a full pipe (kept for debugging).
        spawn("dsd-stderr", move || {
            for line in BufReader::new(stderr).lines() {
                if line.is_err() {
                    break;
                }
            }
        })?;

        let activity = Arc::new(AtomicU64::new(0));
        let blocked = Arc::new(AtomicBool::new(false));
        let (act, blk) = (activity.clone(), blocked.clone());
        spawn("dsd-api", move || {
            if let Err(e) = api::run(port, |ev| {
                let ok = Protocols(allowed.load(Ordering::Relaxed));
                let ev = match ev {
                    ApiEvent::Calls(calls) => {
                        let active = |c: &CallInfo| c.active && !c.protocol.is_empty();
                        let heard = calls.iter().any(|c| active(c) && ok.allows(&c.protocol));
                        let other = calls.iter().any(|c| active(c) && !ok.allows(&c.protocol));
                        blk.store(other && !heard, Ordering::Relaxed);
                        if heard {
                            act.fetch_add(1, Ordering::Relaxed);
                        }
                        ApiEvent::Calls(
                            calls
                                .into_iter()
                                .filter(|c| c.protocol.is_empty() || ok.allows(&c.protocol))
                                .collect(),
                        )
                    }
                    ApiEvent::Quality(q) => {
                        if blk.load(Ordering::Relaxed) {
                            return;
                        }
                        act.fetch_add(1, Ordering::Relaxed);
                        ApiEvent::Quality(q)
                    }
                };
                on_event(ev)
            }) {
                eprintln!("{e}");
            }
        })?;

        Ok(Self {
            child,
            tx: Some(tx),
            audio: cons,
            scale: input_scale(),
            dropped: 0,
            activity,
            blocked,
            flag,
        })
    }

    /// Counter that grows whenever the decoder reports a synced call or voice quality.
    pub fn activity(&self) -> u64 {
        self.activity.load(Ordering::Relaxed)
    }

    /// A call of a protocol the user did not select is on air (its audio is muted).
    pub fn blocked(&self) -> bool {
        self.blocked.load(Ordering::Relaxed)
    }

    /// The dsd-neo frame-type option this process runs with.
    pub fn flag(&self) -> &'static str {
        self.flag
    }

    /// Input blocks dropped because the decoder fell behind (should stay 0).
    pub fn dropped_blocks(&self) -> u64 {
        self.dropped
    }

    /// Queues discriminator audio for the decoder. Drops the block if the decoder lags.
    pub fn feed(&mut self, audio: &[f32]) {
        let Some(tx) = &self.tx else { return };
        let block: Vec<i16> = audio
            .iter()
            .map(|v| (v * self.scale).clamp(-32768.0, 32767.0) as i16)
            .collect();
        match tx.try_send(block) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => self.dropped += 1,
            Err(TrySendError::Disconnected(_)) => self.tx = None,
        }
    }

    /// Moves decoded voice (mono, [`OUTPUT_RATE`]) into `out` (cleared first).
    pub fn take_audio(&mut self, out: &mut Vec<f32>) {
        out.clear();
        out.extend(self.audio.pop_iter());
    }

    pub fn is_alive(&mut self) -> bool {
        self.tx.is_some() && matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.tx = None; // closes stdin
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn free_port() -> Result<u16, String> {
    let l = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
    l.local_addr().map(|a| a.port()).map_err(|e| e.to_string())
}

/// Finds the dsd-neo executable: `SDR_PLAY_DSD` env var, next to our executable,
/// then the development copy under `tools/`.
pub fn find_executable() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "dsd-neo.exe"
    } else {
        "dsd-neo"
    };
    let mut candidates = Vec::new();
    if let Ok(p) = std::env::var("SDR_PLAY_DSD") {
        candidates.push(PathBuf::from(p));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("dsd-neo").join("bin").join(name));
            candidates.push(dir.join(name));
        }
    }
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tools")
            .join("dsd-neo")
            .join("bin")
            .join(name),
    );
    candidates.into_iter().find(|p| p.is_file())
}
