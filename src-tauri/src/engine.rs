//! Receiver engine: owns the device on a dedicated thread, reads I/Q, and feeds
//! the DSP chain (spectrum + demodulator + audio). Controlled through a command
//! channel. Independent of Tauri so it can be driven from tests and examples.

use crate::audio::AudioOut;
use crate::decoder::{self, ApiEvent, Decoder, EventSink};
use crate::device::RtlSdr;
use crate::dsp::agc::AutoGain;
use crate::dsp::demod::{Demodulator, Mode};
use crate::dsp::{self, spectrum::SpectrumAnalyzer, Complex32};
use serde::Deserialize;
use std::io::Write;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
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
        }
    }
}

#[derive(Debug)]
pub enum Command {
    /// Retune hardware center and/or the VFO in one step.
    SetTuning { center_hz: u32, vfo_offset_hz: i32 },
    SetGain(Option<i32>),
    SetPpm(i32),
    SetFftSize(usize),
    SetMode(Mode),
    SetSquelch(Option<f32>),
    SetVolume(f32),
    /// Write raw u8 I/Q (as read from the device) to this file until stopped.
    StartRecording(std::path::PathBuf),
    StopRecording,
    Stop,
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
    ) -> Result<Self, String> {
        dev.set_sample_rate(cfg.sample_rate)?;
        dev.set_center_freq(cfg.center_hz)?;
        dev.set_ppm(cfg.ppm)?;
        // Automatic gain is handled by our software AGC on top of a manual tuner gain.
        dev.set_gain(Some(cfg.gain.unwrap_or(AUTO_GAIN_START)))?;

        let (tx, rx) = mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("sdr-reader".into())
            .spawn(move || run(dev, cfg, rx, on_frame, on_error, on_event))
            .map_err(|e| e.to_string())?;
        Ok(Self { tx, handle: Some(handle) })
    }

    pub fn send(&self, cmd: Command) -> Result<(), String> {
        self.tx.send(cmd).map_err(|_| "engine is not running".to_string())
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
    let mut auto_gain = if cfg.gain.is_none() { AutoGain::new(tuner_gains.clone(), AUTO_GAIN_START) } else { None };
    let mut gain_tenths = cfg.gain.unwrap_or(AUTO_GAIN_START);
    if let Some(a) = &auto_gain {
        gain_tenths = a.gain();
        let _ = dev.set_gain(Some(gain_tenths));
    }

    let mut demod = Demodulator::new(cfg.mode, sample_rate, vfo_offset as f64);
    demod.set_squelch(cfg.squelch_db);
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

    let mut recording: Option<std::io::BufWriter<std::fs::File>> = None;

    // Digital mode: discriminator audio goes to dsd-neo, its decoded voice to the speaker.
    let mut decoder: Option<Decoder> = None;
    let mut decoded: Vec<f32> = Vec::new();
    let sync_decoder = |mode: Mode,
                            decoder: &mut Option<Decoder>,
                            audio: &mut Option<AudioOut>,
                            analog_rate: u32,
                            on_error: &mut ErrorSink| {
        let want = mode == Mode::Digital;
        if want && decoder.is_none() {
            match decoder::find_executable() {
                Some(exe) => match Decoder::spawn(&exe, on_event.clone()) {
                    Ok(d) => *decoder = Some(d),
                    Err(e) => on_error(e, false),
                },
                None => on_error("dsd-neo not found; digital decoding is unavailable".into(), false),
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
    sync_decoder(cfg.mode, &mut decoder, &mut audio, demod.audio_rate(), &mut on_error);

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
                Command::SetTuning { center_hz, vfo_offset_hz } => {
                    vfo_offset = vfo_offset_hz;
                    demod.set_offset(vfo_offset as f64);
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
                    gain_tenths = g.or(auto_gain.as_ref().map(|a| a.gain())).unwrap_or(gain_tenths);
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
                        sync_decoder(m, &mut decoder, &mut audio, demod.audio_rate(), &mut on_error);
                    }
                    Ok(())
                }
                Command::SetSquelch(s) => {
                    demod.set_squelch(s);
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
            };
            if let Err(e) = res {
                // Non-fatal: keep streaming with the previous setting.
                on_error(format!("command failed: {e}"), false);
            }
        }

        let raw = match stream.recv(Duration::from_secs(2)) {
            Ok(block) => block,
            Err(_) => {
                on_error("device stopped delivering samples (unplugged?)".into(), true);
                return;
            }
        };
        let n = raw.len();
        let dropped = stream.dropped_samples();
        if dropped > reported_drops && last_drop_report.elapsed() > Duration::from_secs(5) {
            on_error(
                format!("{} samples lost: the computer is too busy to keep up", dropped - reported_drops),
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
        spectrum.process(&iq);

        let (p, open) = demod.process(&iq, &mut audio_buf);
        // Smooth the meter a little so it is readable.
        channel_db = 0.7 * channel_db + 0.3 * p;
        if let Some(d) = decoder.as_mut() {
            d.feed(&audio_buf);
            d.take_audio(&mut decoded);
            if let Some(a) = audio.as_mut() {
                a.push(&decoded);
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
