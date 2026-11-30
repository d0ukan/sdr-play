//! Receiver engine: owns the device on a dedicated thread, reads I/Q, and feeds
//! the DSP chain (spectrum + demodulator + audio). Controlled through a command
//! channel. Independent of Tauri so it can be driven from tests and examples.

use crate::audio::AudioOut;
use crate::decoder::{self, ApiEvent, Decoder, EventSink, Protocols};
use crate::device::RtlSdr;
use crate::dsp::agc::AutoGain;
use crate::dsp::demod::{Demodulator, Mode};
use crate::dsp::{self, spectrum::SpectrumAnalyzer, Complex32};
use crate::scanner::{self, ScanConfig};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Bytes per USB read: 32768 complex samples (~14 ms at 2.4 MS/s).
const READ_BYTES: usize = 65536;
/// Software AGC starting tuner gain, tenths of a dB.
const AUTO_GAIN_START: i32 = 300;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EngineConfig {
    pub center_hz: u32,
    /// Listening frequency relative to `center_hz`.
    pub vfo_offset_hz: i32,
    pub sample_rate: u32,
    /// Tenths of a dB; `None` = automatic gain.
    pub gain: Option<i32>,
    pub ppm: i32,
    pub fft_size: usize,
    pub fps: u32,
    pub mode: Mode,
    /// Channel power threshold in dBFS; `None` = squelch off.
    pub squelch_db: Option<f32>,
    pub volume: f32,
    /// Play audio on the default output device.
    pub audio: bool,
    /// Digital mode: protocols to decode (plus optional analog FM).
    pub protocols: Protocols,
    /// Updated with the listening frequency (Hz) while listening, for the call log.
    #[serde(skip)]
    pub listen_hz: Option<Arc<AtomicU32>>,
    /// Decode APRS packets from the audio in FM mode.
    pub aprs: bool,
    #[serde(skip)]
    pub on_aprs: Option<crate::aprs::AprsSink>,
    /// Signal identification results for the listened channel.
    #[serde(skip)]
    pub on_ident: Option<crate::ident::IdentSink>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            center_hz: 100_000_000,
            vfo_offset_hz: 0,
            sample_rate: 2_400_000,
            gain: None,
            ppm: 0,
            fft_size: 2048,
            fps: 25,
            mode: Mode::Nfm,
            squelch_db: None,
            volume: 0.5,
            audio: true,
            protocols: Protocols::default(),
            listen_hz: None,
            aprs: true,
            on_aprs: None,
            on_ident: None,
        }
    }
}

#[derive(Debug)]
pub enum Command {
    /// Retune hardware center and/or the VFO in one step.
    SetTuning {
        center_hz: u32,
        vfo_offset_hz: i32,
    },
    SetGain(Option<i32>),
    SetPpm(i32),
    SetFftSize(usize),
    SetMode(Mode),
    SetSquelch(Option<f32>),
    SetVolume(f32),
    /// Write raw u8 I/Q (as read from the device) to this file until stopped.
    StartRecording(std::path::PathBuf),
    StopRecording,
    StartScan(ScanConfig),
    StopScan,
    /// Leave the held channel now and ignore it for a while.
    ScanSkip,
    /// Digital mode: which protocols to hear.
    SetProtocols(Protocols),
    /// Decode APRS in FM mode.
    SetAprs(bool),
    /// Live change of the scan threshold (dB above the noise floor).
    SetScanThreshold(f32),
    /// Channels the scanner never stops on.
    SetLockouts(Vec<u32>),
    Stop,
}

/// Scanner notifications for the UI.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ScanEvent {
    /// `state`: "off" | "sweeping" | "holding". `freqHz`: hop center or held channel.
    #[serde(rename_all = "camelCase")]
    Status { state: &'static str, freq_hz: u32 },
    /// Active channels seen in one hop.
    #[serde(rename_all = "camelCase")]
    Hits { hits: Vec<ScanHit> },
    /// A full pass over the band finished.
    #[serde(rename_all = "camelCase")]
    Sweep { duration_ms: u32 },
    /// Digital mode gave up on a held channel; `locked` when it became a lockout.
    #[serde(rename_all = "camelCase")]
    Undecoded { freq_hz: u32, locked: bool },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanHit {
    pub freq_hz: u32,
    pub level_db: f32,
}

pub type ScanSink = Box<dyn FnMut(ScanEvent) + Send>;

impl Scanner {
    /// Moves to the next hop (wrapping and reporting a finished sweep) and returns
    /// the center frequency to tune.
    fn advance(&mut self, on_scan: &mut ScanSink) -> u32 {
        self.idx += 1;
        if self.idx >= self.hops.len() {
            self.idx = 0;
            on_scan(ScanEvent::Sweep {
                duration_ms: self.sweep_start.elapsed().as_millis() as u32,
            });
            self.sweep_start = Instant::now();
        }
        self.phase = ScanPhase::Settle(SCAN_SETTLE_BLOCKS);
        self.fft.reset();
        let hop = self.hops[self.idx];
        on_scan(ScanEvent::Status {
            state: "sweeping",
            freq_hz: hop,
        });
        hop
    }
}

/// Blocks (~14 ms each) discarded after a retune while the tuner settles.
const SCAN_SETTLE_BLOCKS: u32 = 2;
/// Blocks averaged per hop measurement.
const SCAN_MEASURE_BLOCKS: u32 = 3;
const SCAN_FFT: usize = 8192;
/// Channel width used for power measurement.
const SCAN_CHANNEL_BW: f64 = 8_000.0;
/// A skipped channel is ignored for this long.
const SCAN_SKIP_FOR: Duration = Duration::from_secs(30);
/// While holding, the channel counts as active down to threshold minus this.
const SCAN_HOLD_HYSTERESIS_DB: f32 = 3.0;
/// Hardware center sits this far above a held channel (keeps it off DC).
const SCAN_HOLD_OFFSET: i64 = 250_000;
/// Digital mode: a held channel that never decodes within this time is skipped.
const SCAN_DIGITAL_GRACE: Duration = Duration::from_secs(4);
/// ...and ignored for this long (usually a steady carrier or a non-voice signal).
const SCAN_UNDECODED_SKIP: Duration = Duration::from_secs(300);
/// "Skip for this session" (until the scan is restarted).
const SCAN_SESSION_SKIP: Duration = Duration::from_secs(24 * 3600);
/// Digital mode: narrower than this is a plain carrier, not a digital signal.
const SCAN_MIN_DIGITAL_WIDTH_HZ: f64 = 2_500.0;
/// Digital + FM: analog audio starts only after the squelch has been open this
/// long with no digital call, so a digital burst is not heard as buzz first.
const ANALOG_FALLBACK_DELAY: Duration = Duration::from_millis(700);
/// ...and not within this long after the last decoded digital activity.
const ANALOG_AFTER_DIGITAL: Duration = Duration::from_millis(1500);

enum ScanPhase {
    Settle(u32),
    Measure(u32),
    Hold {
        freq: u32,
        quiet_since: Option<Instant>,
        measured: u32,
        started: Instant,
        /// Decoder activity counter when the hold began (digital mode only).
        act0: Option<u64>,
    },
}

struct Scanner {
    cfg: ScanConfig,
    hops: Vec<u32>,
    idx: usize,
    phase: ScanPhase,
    fft: SpectrumAnalyzer,
    sweep_start: Instant,
    skip_until: HashMap<u32, Instant>,
}

/// One display frame: spectrum plus the current channel state.
pub struct Frame {
    pub center_hz: u32,
    pub sample_rate: u32,
    pub vfo_offset_hz: i32,
    /// Power inside the demodulated channel, dBFS.
    pub channel_db: f32,
    pub squelch_open: bool,
    /// Current tuner gain, tenths of a dB.
    pub gain_tenths: i32,
    /// Gain is chosen by the software AGC.
    pub auto_gain: bool,
    pub bins_db: Vec<f32>,
}

impl Frame {
    pub const HEADER_LEN: usize = 24;

    /// Wire format (little endian): u32 center_hz, u32 sample_rate, i32 vfo_offset_hz,
    /// f32 channel_db, u32 flags (bit0 = squelch open, bit1 = auto gain),
    /// i32 gain_tenths, then f32 bins.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::HEADER_LEN + self.bins_db.len() * 4);
        out.extend_from_slice(&self.center_hz.to_le_bytes());
        out.extend_from_slice(&self.sample_rate.to_le_bytes());
        out.extend_from_slice(&self.vfo_offset_hz.to_le_bytes());
        out.extend_from_slice(&self.channel_db.to_le_bytes());
        let flags = self.squelch_open as u32 | (self.auto_gain as u32) << 1;
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&self.gain_tenths.to_le_bytes());
        for v in &self.bins_db {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }
}

pub type FrameSink = Box<dyn FnMut(Frame) + Send>;
/// (message, fatal). Fatal means the engine thread has stopped.
pub type ErrorSink = Box<dyn FnMut(String, bool) + Send>;

pub struct Engine {
    tx: Sender<Command>,
    handle: Option<JoinHandle<()>>,
}

impl Engine {
    /// Applies `cfg` to the device and starts the reader thread.
    /// `on_error` receives non-fatal warnings and the fatal error that stops the engine.
    pub fn start(
        mut dev: RtlSdr,
        cfg: EngineConfig,
        on_frame: FrameSink,
        on_error: ErrorSink,
        on_event: EventSink,
        on_scan: ScanSink,
    ) -> Result<Self, String> {
        dev.set_sample_rate(cfg.sample_rate)?;
        dev.set_center_freq(cfg.center_hz)?;
        dev.set_ppm(cfg.ppm)?;
        // Automatic gain is handled by our software AGC on top of a manual tuner gain.
        dev.set_gain(Some(cfg.gain.unwrap_or(AUTO_GAIN_START)))?;

        let (tx, rx) = mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("sdr-reader".into())
            .spawn(move || run(dev, cfg, rx, on_frame, on_error, on_event, on_scan))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            tx,
            handle: Some(handle),
        })
    }

    pub fn send(&self, cmd: Command) -> Result<(), String> {
        self.tx
            .send(cmd)
            .map_err(|_| "engine is not running".to_string())
    }

    pub fn is_running(&self) -> bool {
        self.handle.as_ref().is_some_and(|h| !h.is_finished())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run(
    mut dev: RtlSdr,
    cfg: EngineConfig,
    rx: Receiver<Command>,
    mut on_frame: FrameSink,
    mut on_error: ErrorSink,
    on_event: EventSink,
    mut on_scan: ScanSink,
) {
    // A dedicated USB thread keeps the device serviced; we consume whole blocks here.
    let stream = match dev.start_stream(32, READ_BYTES as u32, 256) {
        Ok(s) => s,
        Err(e) => {
            on_error(format!("cannot start streaming: {e}"), true);
            return;
        }
    };
    let mut reported_drops = 0u64;
    let mut last_drop_report = Instant::now() - Duration::from_secs(10);
    let mut iq: Vec<Complex32> = Vec::with_capacity(READ_BYTES / 2);
    let mut audio_buf: Vec<f32> = Vec::new();
    let mut spectrum = SpectrumAnalyzer::new(cfg.fft_size);
    let frame_interval = Duration::from_secs_f64(1.0 / cfg.fps.max(1) as f64);
    let mut last_frame = Instant::now();
    let sample_rate = dev.sample_rate();
    let mut center = dev.center_freq();
    let mut vfo_offset = cfg.vfo_offset_hz;
    let tuner_gains = dev.tuner_gains();
    let mut auto_gain = if cfg.gain.is_none() {
        AutoGain::new(tuner_gains.clone(), AUTO_GAIN_START)
    } else {
        None
    };
    let mut gain_tenths = cfg.gain.unwrap_or(AUTO_GAIN_START);
    if let Some(a) = &auto_gain {
        gain_tenths = a.gain();
        let _ = dev.set_gain(Some(gain_tenths));
    }

    let mut demod = Demodulator::new(cfg.mode, sample_rate, vfo_offset as f64);
    demod.set_squelch(cfg.squelch_db);
    let mut squelch_db = cfg.squelch_db;
    let mut aprs_on = cfg.aprs;
    let mut aprs_rx: Option<crate::aprs::Receiver> = None;
    let mut ident = crate::ident::Analyzer::new(demod.if_rate(), 0.5);
    let mut ident_center = center;
    let mut ident_offset = vfo_offset;
    // Digital mode with AM as the analog fallback: a second, AM demodulator on the same channel.
    let mut aux: Option<Demodulator> = None;
    let mut aux_buf: Vec<f32> = Vec::new();
    let sync_aux =
        |mode: Mode, p: Protocols, aux: &mut Option<Demodulator>, offset: i32, sq: Option<f32>| {
            let want = mode == Mode::Digital && p.am_only();
            if want && aux.is_none() {
                let mut d = Demodulator::new(Mode::Am, sample_rate, offset as f64);
                d.set_squelch(sq);
                *aux = Some(d);
            } else if !want {
                *aux = None;
            }
        };
    sync_aux(cfg.mode, cfg.protocols, &mut aux, vfo_offset, squelch_db);
    // The audio stream lives on this thread (cpal streams are not Send).
    let mut audio = if cfg.audio {
        match AudioOut::new(demod.audio_rate()) {
            Ok(mut a) => {
                a.set_volume(cfg.volume);
                Some(a)
            }
            Err(e) => {
                on_error(format!("audio output unavailable: {e}"), false);
                None
            }
        }
    } else {
        None
    };
    let mut channel_db = -120.0f32;
    let mut dc_block = dsp::DcBlocker::default();

    let mut recording: Option<std::io::BufWriter<std::fs::File>> = None;
    let mut scan: Option<Scanner> = None;
    let mut lockouts: HashSet<u32> = HashSet::new();

    // Digital mode: discriminator audio goes to dsd-neo, its decoded voice to the speaker.
    let mut decoder: Option<Decoder> = None;
    let mut decoded: Vec<f32> = Vec::new();
    let mut protocols = cfg.protocols;
    let allowed = Arc::new(AtomicU32::new(protocols.0));
    let mut last_digital = Instant::now() - ANALOG_AFTER_DIGITAL;
    let mut open_since: Option<Instant> = None;
    let mut last_act = 0u64;
    let mut analog8k: Vec<f32> = Vec::new();
    let sync_decoder = |mode: Mode,
                        protocols: Protocols,
                        decoder: &mut Option<Decoder>,
                        audio: &mut Option<AudioOut>,
                        analog_rate: u32,
                        on_error: &mut ErrorSink| {
        let want = mode == Mode::Digital;
        let flag = protocols.dsd_flag();
        if want && decoder.as_ref().is_some_and(|d| d.flag() != flag) {
            *decoder = None; // restart with the decoder for the new protocol set
            on_event(ApiEvent::Calls(Vec::new()));
        }
        if want && decoder.is_none() {
            match decoder::find_executable() {
                Some(exe) => match Decoder::spawn(&exe, flag, allowed.clone(), on_event.clone()) {
                    Ok(d) => *decoder = Some(d),
                    Err(e) => on_error(e, false),
                },
                None => on_error(
                    "dsd-neo not found; digital decoding is unavailable".into(),
                    false,
                ),
            }
        } else if !want && decoder.is_some() {
            *decoder = None;
            on_event(ApiEvent::Calls(Vec::new()));
        }
        if let Some(a) = audio.as_mut() {
            if decoder.is_some() {
                // Decoded voice arrives in 60 ms bursts: two bursts of cushion is
                // enough now that the input stream is gap-free; keep latency low.
                a.set_input_rate(decoder::OUTPUT_RATE);
                a.set_buffering(120, 400);
            } else {
                a.set_input_rate(analog_rate);
                a.set_buffering(60, 250);
            }
        }
    };
    sync_decoder(
        cfg.mode,
        protocols,
        &mut decoder,
        &mut audio,
        demod.audio_rate(),
        &mut on_error,
    );

    loop {
        // Apply pending commands between reads.
        loop {
            let cmd = match rx.try_recv() {
                Ok(c) => c,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            };
            let res = match cmd {
                Command::Stop => return,
                Command::SetTuning {
                    center_hz,
                    vfo_offset_hz,
                } => {
                    // Manual tuning takes over from the scanner.
                    if scan.take().is_some() {
                        on_scan(ScanEvent::Status {
                            state: "off",
                            freq_hz: 0,
                        });
                    }
                    vfo_offset = vfo_offset_hz;
                    demod.set_offset(vfo_offset as f64);
                    if let Some(a) = aux.as_mut() {
                        a.set_offset(vfo_offset as f64);
                    }
                    if center_hz != center {
                        dev.set_center_freq(center_hz).map(|_| {
                            center = dev.center_freq();
                            spectrum.reset();
                        })
                    } else {
                        Ok(())
                    }
                }
                Command::SetGain(g) => {
                    auto_gain = match g {
                        None => AutoGain::new(tuner_gains.clone(), gain_tenths),
                        Some(_) => None,
                    };
                    gain_tenths = g
                        .or(auto_gain.as_ref().map(|a| a.gain()))
                        .unwrap_or(gain_tenths);
                    dev.set_gain(Some(gain_tenths))
                }
                Command::SetPpm(p) => dev.set_ppm(p),
                Command::SetFftSize(n) => {
                    if n.is_power_of_two() && (256..=65536).contains(&n) {
                        spectrum = SpectrumAnalyzer::new(n);
                    }
                    Ok(())
                }
                Command::SetMode(m) => {
                    if m != demod.mode() {
                        demod = demod.with_mode(m, vfo_offset as f64);
                        sync_aux(m, protocols, &mut aux, vfo_offset, squelch_db);
                        sync_decoder(
                            m,
                            protocols,
                            &mut decoder,
                            &mut audio,
                            demod.audio_rate(),
                            &mut on_error,
                        );
                    }
                    Ok(())
                }
                Command::SetSquelch(s) => {
                    demod.set_squelch(s);
                    squelch_db = s;
                    if let Some(a) = aux.as_mut() {
                        a.set_squelch(s);
                    }
                    Ok(())
                }
                Command::SetVolume(v) => {
                    if let Some(a) = audio.as_mut() {
                        a.set_volume(v);
                    }
                    Ok(())
                }
                Command::StartRecording(path) => std::fs::File::create(&path)
                    .map(|f| recording = Some(std::io::BufWriter::with_capacity(1 << 20, f)))
                    .map_err(|e| format!("cannot create {}: {e}", path.display())),
                Command::StopRecording => {
                    if let Some(mut w) = recording.take() {
                        let _ = w.flush();
                    }
                    Ok(())
                }
                Command::StartScan(cfg) => {
                    let hops = scanner::hop_centers(&cfg, sample_rate);
                    let first = hops[0];
                    scan = Some(Scanner {
                        cfg,
                        hops,
                        idx: 0,
                        phase: ScanPhase::Settle(SCAN_SETTLE_BLOCKS),
                        fft: SpectrumAnalyzer::new(SCAN_FFT),
                        sweep_start: Instant::now(),
                        skip_until: HashMap::new(),
                    });
                    on_scan(ScanEvent::Status {
                        state: "sweeping",
                        freq_hz: first,
                    });
                    dev.set_center_freq(first).map(|_| {
                        center = dev.center_freq();
                        spectrum.reset();
                    })
                }
                Command::StopScan => {
                    scan = None;
                    on_scan(ScanEvent::Status {
                        state: "off",
                        freq_hz: 0,
                    });
                    Ok(())
                }
                Command::SetAprs(on) => {
                    aprs_on = on;
                    Ok(())
                }
                Command::SetProtocols(p) => {
                    protocols = p;
                    allowed.store(p.0, Ordering::Relaxed);
                    sync_aux(demod.mode(), p, &mut aux, vfo_offset, squelch_db);
                    sync_decoder(
                        demod.mode(),
                        protocols,
                        &mut decoder,
                        &mut audio,
                        demod.audio_rate(),
                        &mut on_error,
                    );
                    Ok(())
                }
                Command::SetScanThreshold(db) => {
                    if let Some(sc) = scan.as_mut() {
                        sc.cfg.threshold_db = db;
                    }
                    Ok(())
                }
                Command::ScanSkip => {
                    if let Some(sc) = scan.as_mut() {
                        if let ScanPhase::Hold { freq, .. } = sc.phase {
                            sc.skip_until.insert(freq, Instant::now() + SCAN_SKIP_FOR);
                            let hop = sc.advance(&mut on_scan);
                            if dev.set_center_freq(hop).is_ok() {
                                center = dev.center_freq();
                                spectrum.reset();
                            }
                        }
                    }
                    Ok(())
                }
                Command::SetLockouts(list) => {
                    lockouts = list.into_iter().collect();
                    Ok(())
                }
            };
            if let Err(e) = res {
                // Non-fatal: keep streaming with the previous setting.
                on_error(format!("command failed: {e}"), false);
            }
        }

        let raw = match stream.recv(Duration::from_secs(2)) {
            Ok(block) => block,
            Err(_) => {
                on_error(
                    "device stopped delivering samples (unplugged?)".into(),
                    true,
                );
                return;
            }
        };
        let n = raw.len();
        let dropped = stream.dropped_samples();
        if dropped > reported_drops && last_drop_report.elapsed() > Duration::from_secs(5) {
            on_error(
                format!(
                    "{} samples lost: the computer is too busy to keep up",
                    dropped - reported_drops
                ),
                false,
            );
            reported_drops = dropped;
            last_drop_report = Instant::now();
        }
        if let Some(g) = auto_gain.as_mut().and_then(|a| a.update(&raw[..n])) {
            if dev.set_gain(Some(g)).is_ok() {
                gain_tenths = g;
            }
        }
        if let Some(w) = recording.as_mut() {
            if let Err(e) = w.write_all(&raw[..n]) {
                on_error(format!("recording stopped: {e}"), false);
                recording = None;
            }
        }
        dsp::u8_iq_to_complex(&raw[..n], &mut iq);
        dc_block.process(&mut iq);
        spectrum.process(&iq);

        // Scanner: while sweeping, blocks only feed the hop measurement (no audio).
        let mut listening = true;
        let dec_act = decoder.as_ref().map(|d| d.activity());
        if let Some(sc) = scan.as_mut() {
            let now = Instant::now();
            match sc.phase {
                ScanPhase::Settle(k) => {
                    listening = false;
                    sc.phase = if k > 1 {
                        ScanPhase::Settle(k - 1)
                    } else {
                        ScanPhase::Measure(0)
                    };
                }
                ScanPhase::Measure(m) => {
                    listening = false;
                    sc.fft.process(&iq);
                    if m + 1 < SCAN_MEASURE_BLOCKS {
                        sc.phase = ScanPhase::Measure(m + 1);
                    } else if let Some(bins) = sc.fft.take_db() {
                        sc.skip_until.retain(|_, t| *t > now);
                        let skip = &sc.skip_until;
                        let (_, mut hits) = scanner::detect(
                            &bins,
                            center,
                            sample_rate,
                            &sc.cfg,
                            SCAN_CHANNEL_BW,
                            |f| lockouts.contains(&f) || skip.contains_key(&f),
                        );
                        if dec_act.is_some() && sc.cfg.skip_carriers && !protocols.has_analog() {
                            hits.retain(|h| {
                                scanner::occupied_width(
                                    &bins,
                                    center,
                                    sample_rate,
                                    h.freq_hz,
                                    SCAN_CHANNEL_BW,
                                ) >= SCAN_MIN_DIGITAL_WIDTH_HZ
                            });
                        }
                        if !hits.is_empty() {
                            on_scan(ScanEvent::Hits {
                                hits: hits
                                    .iter()
                                    .map(|h| ScanHit {
                                        freq_hz: h.freq_hz,
                                        level_db: h.above_floor_db,
                                    })
                                    .collect(),
                            });
                        }
                        let target = if let Some(h) = hits.first() {
                            // Hold the strongest channel, tuned off DC.
                            let c = (h.freq_hz as i64 + SCAN_HOLD_OFFSET) as u32;
                            sc.phase = ScanPhase::Hold {
                                freq: h.freq_hz,
                                quiet_since: None,
                                measured: 0,
                                started: now,
                                act0: dec_act,
                            };
                            on_scan(ScanEvent::Status {
                                state: "holding",
                                freq_hz: h.freq_hz,
                            });
                            Some((c, h.freq_hz))
                        } else {
                            let hop = sc.advance(&mut on_scan);
                            Some((hop, 0))
                        };
                        if let Some((c, held)) = target {
                            if dev.set_center_freq(c).is_ok() {
                                center = dev.center_freq();
                                spectrum.reset();
                                if held != 0 {
                                    vfo_offset = held as i32 - center as i32;
                                    demod.set_offset(vfo_offset as f64);
                                    if let Some(a) = aux.as_mut() {
                                        a.set_offset(vfo_offset as f64);
                                    }
                                }
                            }
                        }
                    }
                }
                ScanPhase::Hold {
                    freq,
                    quiet_since,
                    measured,
                    started,
                    act0,
                } => {
                    sc.fft.process(&iq);
                    let mut next = ScanPhase::Hold {
                        freq,
                        quiet_since,
                        measured: measured + 1,
                        started,
                        act0,
                    };
                    // Digital: nothing decodable here (steady carrier, analog, data) -> move on.
                    // Digital: nothing decodable here (steady carrier, analog, data), or only
                    // a protocol the user did not select -> move on. With FM on, analog counts.
                    let blocked = decoder.as_ref().is_some_and(|d| d.blocked());
                    let undecoded = act0.is_some()
                        && (blocked
                            || (!protocols.has_analog()
                                && dec_act == act0
                                && now - started >= SCAN_DIGITAL_GRACE));
                    if undecoded {
                        let locked = sc.cfg.undecoded == scanner::Undecoded::Lock;
                        if locked {
                            lockouts.insert(freq);
                        } else {
                            let d = if sc.cfg.undecoded == scanner::Undecoded::Session {
                                SCAN_SESSION_SKIP
                            } else {
                                SCAN_UNDECODED_SKIP
                            };
                            sc.skip_until.insert(freq, now + d);
                        }
                        on_scan(ScanEvent::Undecoded {
                            freq_hz: freq,
                            locked,
                        });
                        let hop = sc.advance(&mut on_scan);
                        if dev.set_center_freq(hop).is_ok() {
                            center = dev.center_freq();
                            spectrum.reset();
                        }
                        next = ScanPhase::Settle(SCAN_SETTLE_BLOCKS);
                    } else if measured + 1 >= SCAN_MEASURE_BLOCKS {
                        if let Some(bins) = sc.fft.take_db() {
                            let level = scanner::level_above_floor(
                                &bins,
                                center,
                                sample_rate,
                                &sc.cfg,
                                SCAN_CHANNEL_BW,
                                freq,
                            );
                            let active = level.is_some_and(|l| {
                                l >= sc.cfg.threshold_db - SCAN_HOLD_HYSTERESIS_DB
                            });
                            let quiet = if active {
                                None
                            } else {
                                Some(quiet_since.unwrap_or(now))
                            };
                            next = ScanPhase::Hold {
                                freq,
                                quiet_since: quiet,
                                measured: 0,
                                started,
                                act0,
                            };
                            if quiet.is_some_and(|q| {
                                now - q >= Duration::from_millis(sc.cfg.hang_ms as u64)
                            }) {
                                let hop = sc.advance(&mut on_scan);
                                if dev.set_center_freq(hop).is_ok() {
                                    center = dev.center_freq();
                                    spectrum.reset();
                                }
                                next = ScanPhase::Settle(SCAN_SETTLE_BLOCKS);
                            }
                        }
                    }
                    sc.phase = next;
                }
            }
        }

        if !listening {
            // Keep the display alive while sweeping; skip demod, decoder and audio.
            if last_frame.elapsed() >= frame_interval {
                if let Some(bins_db) = spectrum.take_db() {
                    on_frame(Frame {
                        center_hz: center,
                        sample_rate,
                        vfo_offset_hz: vfo_offset,
                        channel_db: -120.0,
                        squelch_open: false,
                        gain_tenths,
                        auto_gain: auto_gain.is_some(),
                        bins_db,
                    });
                    last_frame = Instant::now();
                }
            }
            continue;
        }

        if let Some(l) = &cfg.listen_hz {
            l.store(
                (center as i64 + vfo_offset as i64) as u32,
                Ordering::Relaxed,
            );
        }
        let (p, mut open) = demod.process(&iq, &mut audio_buf);
        // Signal identification of the listened channel.
        if let Some(sink) = &cfg.on_ident {
            if (center, vfo_offset) != (ident_center, ident_offset) {
                ident.reset();
                ident_center = center;
                ident_offset = vfo_offset;
            }
            if let Some(id) = ident.push(demod.if_samples()) {
                (sink.0)(id);
            }
        }
        // APRS: 1200 baud packets in FM audio.
        if aprs_on && demod.mode() == Mode::Nfm && cfg.on_aprs.is_some() {
            let rx = aprs_rx.get_or_insert_with(|| crate::aprs::Receiver::new(demod.audio_rate()));
            let freq = (center as i64 + vfo_offset as i64) as u32;
            let sink = cfg.on_aprs.as_ref().unwrap();
            rx.process(&audio_buf, freq, |pkt| (sink.0)(pkt));
        } else {
            aprs_rx = None;
        }
        let mut analog_src = &audio_buf;
        if let Some(a) = aux.as_mut() {
            // AM fallback: its own squelch decides when analog audio is on air.
            open = a.process(&iq, &mut aux_buf).1;
            analog_src = &aux_buf;
        }
        // Smooth the meter a little so it is readable.
        channel_db = 0.7 * channel_db + 0.3 * p;
        if let Some(d) = decoder.as_mut() {
            d.feed(&audio_buf);
            d.take_audio(&mut decoded);
            let now = Instant::now();
            let act = d.activity();
            if act != last_act || !decoded.is_empty() {
                last_act = act;
                last_digital = now;
            }
            if d.blocked() {
                decoded.clear(); // a protocol the user did not select
            }
            open_since = if open { open_since.or(Some(now)) } else { None };
            // Digital + FM/AM: plain analog audio when no digital call is on air.
            let analog = protocols.has_analog()
                && !d.blocked()
                && decoded.is_empty()
                && now - last_digital >= ANALOG_AFTER_DIGITAL
                && open_since.is_some_and(|t| now - t >= ANALOG_FALLBACK_DELAY);
            if analog {
                // 48 kHz -> 8 kHz (the decoder's output rate); the demod already low-passed it.
                let k = (demod.audio_rate() / decoder::OUTPUT_RATE).max(1) as usize;
                analog8k.clear();
                analog8k.extend(
                    analog_src
                        .chunks(k)
                        .map(|c| c.iter().sum::<f32>() / c.len() as f32),
                );
            }
            if let Some(a) = audio.as_mut() {
                a.push(if analog { &analog8k } else { &decoded });
            }
            if !d.is_alive() {
                on_error("dsd-neo stopped unexpectedly".into(), false);
                decoder = None;
                on_event(ApiEvent::Calls(Vec::new()));
            }
        } else if let Some(a) = audio.as_mut() {
            a.push(&audio_buf);
        }

        if last_frame.elapsed() >= frame_interval {
            if let Some(bins_db) = spectrum.take_db() {
                on_frame(Frame {
                    center_hz: center,
                    sample_rate,
                    vfo_offset_hz: vfo_offset,
                    channel_db,
                    squelch_open: open,
                    gain_tenths,
                    auto_gain: auto_gain.is_some(),
                    bins_db,
                });
                last_frame = Instant::now();
            }
        }
    }
}
