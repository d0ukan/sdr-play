//! APRS receiver: Bell 202 AFSK (1200 baud) on NFM audio -> HDLC/AX.25 frames ->
//! APRS packets (position, message, status, object, ...).
//!
//! Demodulator after the usual software-TNC recipe: band-pass, one-bit sliding
//! correlators for the mark (1200 Hz) and space (2200 Hz) tones, separate AGC on each
//! (radios pre-emphasise, so the tones arrive at different levels), and a digital
//! PLL that samples each bit in its middle.

pub mod ax25;
pub mod parse;

pub use parse::AprsPacket;

/// Receives decoded APRS packets (engine thread).
#[derive(Clone)]
pub struct AprsSink(pub std::sync::Arc<dyn Fn(AprsPacket) + Send + Sync>);

impl std::fmt::Debug for AprsSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AprsSink")
    }
}

/// Digipeaters repeat each packet; the same text from the same station within
/// this window is reported once.
const DUP_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

/// Audio in, parsed and de-duplicated packets out.
pub struct Receiver {
    demod: Demodulator,
    frames: Vec<Vec<u8>>,
    recent: std::collections::HashMap<(String, Vec<u8>), std::time::Instant>,
}

impl Receiver {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            demod: Demodulator::new(sample_rate),
            frames: Vec::new(),
            recent: Default::default(),
        }
    }

    pub fn process(&mut self, audio: &[f32], freq_hz: u32, mut on_packet: impl FnMut(AprsPacket)) {
        self.frames.clear();
        self.demod.process(audio, &mut self.frames);
        let now = std::time::Instant::now();
        for raw in self.frames.drain(..) {
            let Some(f) = ax25::decode(&raw) else {
                continue;
            };
            self.recent
                .retain(|_, t| now.duration_since(*t) < DUP_WINDOW);
            let key = (f.source.clone(), f.info.clone());
            if self.recent.insert(key, now).is_some() {
                continue;
            }
            let mut p = parse::parse(&f);
            p.time_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            p.freq_hz = freq_hz;
            on_packet(p);
        }
    }
}

use std::f32::consts::PI;

const BAUD: f32 = 1200.0;
const MARK_HZ: f32 = 1200.0;
const SPACE_HZ: f32 = 2200.0;

/// Sliding-window quadrature correlator for one tone.
struct Tone {
    step: f32,
    phase: f32,
    i: Vec<f32>,
    q: Vec<f32>,
    pos: usize,
    si: f64,
    sq: f64,
    /// Fast-attack, slow-decay peak, for per-tone AGC.
    peak: f32,
    valley: f32,
}

impl Tone {
    fn new(freq: f32, rate: f32, len: usize) -> Self {
        Self {
            step: 2.0 * PI * freq / rate,
            phase: 0.0,
            i: vec![0.0; len],
            q: vec![0.0; len],
            pos: 0,
            si: 0.0,
            sq: 0.0,
            peak: 0.0,
            valley: 0.0,
        }
    }

    /// Tone amplitude over the last bit, normalised by its own recent range.
    fn push(&mut self, x: f32) -> f32 {
        let (s, c) = self.phase.sin_cos();
        self.phase += self.step;
        if self.phase > 2.0 * PI {
            self.phase -= 2.0 * PI;
        }
        let (ni, nq) = (x * c, x * s);
        self.si += (ni - self.i[self.pos]) as f64;
        self.sq += (nq - self.q[self.pos]) as f64;
        self.i[self.pos] = ni;
        self.q[self.pos] = nq;
        self.pos = (self.pos + 1) % self.i.len();
        let amp = ((self.si * self.si + self.sq * self.sq) as f32).sqrt();
        // AGC: track the tone's on/off levels and map them to roughly -0.5..0.5.
        self.peak = if amp > self.peak {
            amp
        } else {
            self.peak + 0.0002 * (amp - self.peak)
        };
        self.valley = if amp < self.valley {
            amp
        } else {
            self.valley + 0.0002 * (amp - self.valley)
        };
        let span = (self.peak - self.valley).max(1e-9);
        (amp - 0.5 * (self.peak + self.valley)) / span
    }
}

/// AFSK demodulator + HDLC deframer. Feed audio, get AX.25 frames out.
pub struct Demodulator {
    bp: Vec<f32>,
    hist: Vec<f32>,
    hpos: usize,
    mark: Tone,
    space: Tone,
    lp: f32,
    pll: i32,
    pll_step: i32,
    prev_d: bool,
    prev_bit: bool,
    locked_bits: u32,
    hdlc: ax25::Hdlc,
}

impl Demodulator {
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate as f32;
        let bit_len = (rate / BAUD).round() as usize;
        Self {
            bp: bandpass(63, 900.0 / rate, 2500.0 / rate),
            hist: vec![0.0; 63],
            hpos: 0,
            mark: Tone::new(MARK_HZ, rate, bit_len),
            space: Tone::new(SPACE_HZ, rate, bit_len),
            lp: 0.0,
            pll: 0,
            pll_step: ((BAUD / rate) as f64 * 4_294_967_296.0) as u32 as i32,
            prev_d: false,
            prev_bit: false,
            locked_bits: 0,
            hdlc: ax25::Hdlc::default(),
        }
    }

    /// Processes audio; returns every frame with a valid checksum.
    pub fn process(&mut self, audio: &[f32], out: &mut Vec<Vec<u8>>) {
        for &x in audio {
            // Band-pass (FIR, circular history).
            self.hist[self.hpos] = x;
            self.hpos = (self.hpos + 1) % self.hist.len();
            let n = self.hist.len();
            let mut y = 0.0;
            for (k, t) in self.bp.iter().enumerate() {
                y += t * self.hist[(self.hpos + k) % n];
            }
            let d = self.mark.push(y) - self.space.push(y);
            self.lp += 0.5 * (d - self.lp);
            let level = self.lp > 0.0;

            // DPLL: sample when the phase counter wraps; pull it toward 0 on transitions.
            let before = self.pll;
            self.pll = self.pll.wrapping_add(self.pll_step);
            if before > 0 && self.pll < 0 {
                // NRZI: no change = 1, change = 0.
                let bit = level == self.prev_bit;
                self.prev_bit = level;
                if let Some(frame) = self.hdlc.push(bit) {
                    out.push(frame);
                    self.locked_bits = 0;
                }
                self.locked_bits = self.locked_bits.saturating_add(1);
            }
            if level != self.prev_d {
                let inertia = if self.hdlc.in_frame() { 0.74 } else { 0.5 };
                self.pll = (self.pll as f64 * inertia) as i32;
                self.prev_d = level;
            }
        }
    }
}

/// Windowed-sinc band-pass between normalised frequencies `lo` and `hi` (cycles/sample).
fn bandpass(taps: usize, lo: f32, hi: f32) -> Vec<f32> {
    let m = (taps - 1) as f32;
    (0..taps)
        .map(|i| {
            let n = i as f32 - m / 2.0;
            let sinc = |f: f32| {
                if n == 0.0 {
                    2.0 * f
                } else {
                    (2.0 * PI * f * n).sin() / (PI * n)
                }
            };
            let w = 0.42 - 0.5 * (2.0 * PI * i as f32 / m).cos()
                + 0.08 * (4.0 * PI * i as f32 / m).cos();
            (sinc(hi) - sinc(lo)) * w
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AFSK-modulates an AX.25 frame the way a radio's TNC would.
    pub(crate) fn modulate(frame: &[u8], rate: f32, preemph: bool) -> Vec<f32> {
        let mut bits = Vec::new();
        for _ in 0..30 {
            bits.extend(ax25::FLAG_BITS);
        }
        bits.extend(ax25::stuff(&ax25::with_fcs(frame)));
        for _ in 0..4 {
            bits.extend(ax25::FLAG_BITS);
        }
        let mut level = false;
        let mut phase = 0.0f32;
        let mut out = Vec::new();
        let spb = rate / BAUD;
        let mut t = 0.0f32;
        for b in bits {
            if !b {
                level = !level; // NRZI: 0 = change
            }
            t += spb;
            while (out.len() as f32) < t {
                let f = if level { SPACE_HZ } else { MARK_HZ };
                phase += 2.0 * PI * f / rate;
                let amp = if preemph && level {
                    1.0
                } else if preemph {
                    0.5
                } else {
                    1.0
                };
                out.push(0.4 * amp * phase.sin());
            }
        }
        out
    }

    #[test]
    fn decodes_synthetic_packet() {
        let frame = ax25::encode_ui(
            "TA1ABC-9",
            "APRS",
            &["WIDE1-1"],
            b"!4100.00N/02900.00E>test",
        );
        for preemph in [false, true] {
            let mut audio = vec![0.0; 2000];
            audio.extend(modulate(&frame, 48_000.0, preemph));
            audio.extend(vec![0.0; 2000]);
            // A little noise.
            let mut seed = 1u32;
            for v in audio.iter_mut() {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                *v += ((seed >> 16) as f32 / 65536.0 - 0.5) * 0.1;
            }
            let mut demod = Demodulator::new(48_000);
            let mut frames = Vec::new();
            demod.process(&audio, &mut frames);
            assert_eq!(frames.len(), 1, "pre-emphasis {preemph}");
            assert_eq!(frames[0], frame);
        }
    }
}
