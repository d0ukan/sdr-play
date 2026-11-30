//! Channel selection and analog demodulation (NFM / AM / WFM) to 48 kHz audio.
//!
//! Chain: mixer (VFO offset -> 0 Hz) -> decimate to ~240 kHz IF -> mode-specific
//! filtering/demod -> ~48 kHz mono audio. NFM output is the raw discriminator
//! (no de-emphasis), which is also what digital voice decoders expect.

use super::filter::{lowpass, FirDecimator};
use super::nco::Mixer;
use super::Complex32;
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

const IF_TARGET: u32 = 240_000;
const AUDIO_TARGET: u32 = 48_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Nfm,
    Am,
    Wfm,
    /// NFM discriminator fed to the digital voice decoder (DMR, P25, NXDN, ...).
    Digital,
}

impl Mode {
    /// One-sided channel filter cutoff (Hz) at the audio-rate stage.
    fn channel_cutoff(self) -> f32 {
        match self {
            Mode::Nfm | Mode::Digital => 6_500.0,
            Mode::Am => 5_000.0,
            Mode::Wfm => 15_000.0, // audio low-pass after demod
        }
    }
}

pub struct Demodulator {
    mode: Mode,
    in_rate: u32,
    if_rate: u32,
    audio_rate: u32,
    mixer: Mixer,
    dec_if: FirDecimator<Complex32>,
    dec_chan: FirDecimator<Complex32>,
    dec_audio: FirDecimator<f32>,
    prev: Complex32,
    deemph: f32,
    deemph_alpha: f32,
    dc: f32,
    agc: f32,
    /// Discriminator DC (carrier offset) estimate, in units of 5 kHz.
    afc: f32,
    afc_alpha: f32,
    squelch_db: Option<f32>,
    squelch_open: bool,
    // scratch
    mixed: Vec<Complex32>,
    if_buf: Vec<Complex32>,
    chan_buf: Vec<Complex32>,
    wfm_buf: Vec<f32>,
}

impl Demodulator {
    pub fn new(mode: Mode, in_rate: u32, offset_hz: f64) -> Self {
        let f_if = (in_rate as f32 / IF_TARGET as f32).round().max(1.0) as usize;
        let if_rate = in_rate / f_if as u32;
        let f_audio = (if_rate as f32 / AUDIO_TARGET as f32).round().max(1.0) as usize;
        let audio_rate = if_rate / f_audio as u32;

        // IF stage: keep +/-110 kHz (enough for WFM), wide transition is fine because
        // the channel stage removes whatever aliases outside the final band.
        let dec_if = FirDecimator::new(lowpass(128, 110_000.0 / in_rate as f32), f_if);
        let dec_chan =
            FirDecimator::new(lowpass(96, mode.channel_cutoff() / if_rate as f32), f_audio);
        let dec_audio = FirDecimator::new(lowpass(64, 15_000.0 / if_rate as f32), f_audio);

        // 50 us de-emphasis (Europe/Turkey broadcast FM), applied at the IF rate.
        let deemph_alpha = 1.0 - (-1.0 / (if_rate as f32 * 50e-6)).exp();

        Self {
            mode,
            in_rate,
            if_rate,
            audio_rate,
            mixer: Mixer::new(in_rate, offset_hz),
            dec_if,
            dec_chan,
            dec_audio,
            prev: Complex32::new(1.0, 0.0),
            deemph: 0.0,
            deemph_alpha,
            dc: 0.0,
            agc: 1.0,
            afc: 0.0,
            // ~150 ms time constant: settles within the first voice frames of a call.
            afc_alpha: 1.0 / (audio_rate as f32 * 0.15),
            squelch_db: None,
            squelch_open: true,
            mixed: Vec::new(),
            if_buf: Vec::new(),
            chan_buf: Vec::new(),
            wfm_buf: Vec::new(),
        }
    }

    /// Channel-centred IF samples from the last `process` call (VFO at DC).
    pub fn if_samples(&self) -> &[Complex32] {
        &self.if_buf
    }

    pub fn if_rate(&self) -> u32 {
        self.if_rate
    }

    pub fn audio_rate(&self) -> u32 {
        self.audio_rate
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Estimated carrier offset of the received signal in Hz (NFM / digital only).
    pub fn carrier_offset_hz(&self) -> f32 {
        self.afc * 5_000.0
    }

    pub fn set_offset(&mut self, offset_hz: f64) {
        self.mixer.set_offset(offset_hz);
    }

    pub fn set_squelch(&mut self, db: Option<f32>) {
        self.squelch_db = db;
    }

    /// Rebuilds the chain for a new mode, keeping offset and squelch.
    pub fn with_mode(&self, mode: Mode, offset_hz: f64) -> Self {
        let mut d = Self::new(mode, self.in_rate, offset_hz);
        d.squelch_db = self.squelch_db;
        d
    }

    /// Processes one block of wideband I/Q. Appends audio to `audio` (cleared first)
    /// and returns (channel power in dBFS, squelch open).
    pub fn process(&mut self, iq: &[Complex32], audio: &mut Vec<f32>) -> (f32, bool) {
        audio.clear();
        self.mixed.clear();
        self.mixed.extend_from_slice(iq);
        self.mixer.process(&mut self.mixed);

        self.if_buf.clear();
        self.dec_if.process(&self.mixed, &mut self.if_buf);

        let power_db = match self.mode {
            Mode::Wfm => {
                let p = mean_power(&self.if_buf);
                self.wfm_buf.clear();
                let k = self.if_rate as f32 / (2.0 * PI * 75_000.0);
                for &s in &self.if_buf {
                    let d = (s * self.prev.conj()).arg() * k;
                    self.prev = s;
                    self.deemph += self.deemph_alpha * (d - self.deemph);
                    self.wfm_buf.push(self.deemph);
                }
                self.dec_audio.process(&self.wfm_buf, audio);
                p
            }
            Mode::Nfm | Mode::Digital => {
                self.chan_buf.clear();
                self.dec_chan.process(&self.if_buf, &mut self.chan_buf);
                let p = mean_power(&self.chan_buf);
                let k = self.audio_rate as f32 / (2.0 * PI * 5_000.0);
                for &s in &self.chan_buf {
                    let d = (s * self.prev.conj()).arg() * k;
                    self.prev = s;
                    // AFC: a carrier offset shows up as DC on the discriminator. Track it
                    // and remove it, so 4FSK levels stay centred (radios and the SDR can
                    // each be a few ppm off, i.e. >1 kHz at UHF).
                    self.afc += self.afc_alpha * (d - self.afc);
                    audio.push(d - self.afc);
                }
                p
            }
            Mode::Am => {
                self.chan_buf.clear();
                self.dec_chan.process(&self.if_buf, &mut self.chan_buf);
                let p = mean_power(&self.chan_buf);
                for &s in &self.chan_buf {
                    let env = s.norm();
                    self.dc += 0.0005 * (env - self.dc);
                    let a = env - self.dc;
                    // Slow AGC toward ~0.3 peak.
                    let target = 0.3 / (self.dc + 1e-6);
                    self.agc += 0.0005 * (target - self.agc);
                    audio.push(a * self.agc);
                }
                p
            }
        };

        let power_db = 10.0 * (power_db + 1e-20).log10();
        self.squelch_open = match self.squelch_db {
            None => true,
            // 2 dB hysteresis so the squelch doesn't chatter at the threshold.
            Some(th) if self.squelch_open => power_db > th - 2.0,
            Some(th) => power_db > th,
        };
        // The digital decoder needs the continuous discriminator signal to find sync,
        // so squelch only mutes analog audio.
        if !self.squelch_open && self.mode != Mode::Digital {
            audio.iter_mut().for_each(|v| *v = 0.0);
        }
        (power_db, self.squelch_open)
    }
}

fn mean_power(buf: &[Complex32]) -> f32 {
    if buf.is_empty() {
        return 0.0;
    }
    buf.iter().map(|s| s.norm_sqr()).sum::<f32>() / buf.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FM-modulated 1 kHz tone at `offset` Hz with `dev` Hz deviation, sampled at `rate`.
    fn fm_signal(rate: u32, offset: f64, dev: f64, n: usize) -> Vec<Complex32> {
        let mut phase = 0.0f64;
        (0..n)
            .map(|i| {
                let t = i as f64 / rate as f64;
                let f = offset + dev * (2.0 * std::f64::consts::PI * 1000.0 * t).sin();
                phase += 2.0 * std::f64::consts::PI * f / rate as f64;
                Complex32::new(phase.cos() as f32 * 0.5, phase.sin() as f32 * 0.5)
            })
            .collect()
    }

    fn tone_amplitude(audio: &[f32], rate: u32, freq: f32) -> f32 {
        // Single-bin DFT magnitude (peak amplitude).
        let (mut re, mut im) = (0f32, 0f32);
        for (i, v) in audio.iter().enumerate() {
            let w = 2.0 * PI * freq * i as f32 / rate as f32;
            re += v * w.cos();
            im -= v * w.sin();
        }
        2.0 * (re * re + im * im).sqrt() / audio.len() as f32
    }

    #[test]
    fn nfm_recovers_tone_at_offset() {
        let rate = 2_400_000;
        let iq = fm_signal(rate, 300_000.0, 2_500.0, rate as usize / 2);
        let mut d = Demodulator::new(Mode::Nfm, rate, 300_000.0);
        assert_eq!(d.audio_rate(), 48_000);
        let mut audio = Vec::new();
        let mut all = Vec::new();
        for chunk in iq.chunks(32768) {
            let (p, open) = d.process(chunk, &mut audio);
            assert!(open);
            assert!(p > -10.0, "channel power {p}");
            all.extend_from_slice(&audio);
        }
        let settled = &all[4800..];
        let a = tone_amplitude(settled, 48_000, 1000.0);
        // 2.5 kHz deviation, scaled so 5 kHz = 1.0
        assert!((a - 0.5).abs() < 0.05, "amplitude {a}");
    }

    #[test]
    fn afc_removes_carrier_offset() {
        // Transmitter 1.5 kHz high: output must be centred and the offset reported.
        let rate = 2_400_000;
        let iq = fm_signal(rate, 301_500.0, 2_000.0, rate as usize);
        let mut d = Demodulator::new(Mode::Digital, rate, 300_000.0);
        let mut audio = Vec::new();
        let mut all = Vec::new();
        for chunk in iq.chunks(32768) {
            d.process(chunk, &mut audio);
            all.extend_from_slice(&audio);
        }
        let tail = &all[all.len() - 9600..];
        let mean: f32 = tail.iter().sum::<f32>() / tail.len() as f32;
        assert!(mean.abs() < 0.01, "residual DC {mean}");
        assert!(
            (d.carrier_offset_hz() - 1500.0).abs() < 50.0,
            "offset {}",
            d.carrier_offset_hz()
        );
    }

    #[test]
    fn nfm_rejects_signal_outside_channel() {
        let rate = 2_400_000;
        let iq = fm_signal(rate, 300_000.0, 2_500.0, rate as usize / 4);
        let mut d = Demodulator::new(Mode::Nfm, rate, 330_000.0); // 30 kHz away
        let mut audio = Vec::new();
        let mut p_last = 0.0;
        for chunk in iq.chunks(32768) {
            p_last = d.process(chunk, &mut audio).0;
        }
        assert!(p_last < -40.0, "leak {p_last} dB");
    }

    #[test]
    fn squelch_mutes_below_threshold() {
        let rate = 2_400_000;
        let iq = vec![Complex32::new(0.0, 0.0); 32768];
        let mut d = Demodulator::new(Mode::Nfm, rate, 0.0);
        d.set_squelch(Some(-50.0));
        let mut audio = Vec::new();
        let (_, open) = d.process(&iq, &mut audio);
        assert!(!open);
        assert!(audio.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn wfm_recovers_tone() {
        let rate = 2_400_000;
        let iq = fm_signal(rate, -200_000.0, 30_000.0, rate as usize / 2);
        let mut d = Demodulator::new(Mode::Wfm, rate, -200_000.0);
        let mut audio = Vec::new();
        let mut all = Vec::new();
        for chunk in iq.chunks(32768) {
            d.process(chunk, &mut audio);
            all.extend_from_slice(&audio);
        }
        // 30k/75k = 0.4, minus 50us de-emphasis at 1 kHz (~0.95)
        let a = tone_amplitude(&all[4800..], 48_000, 1000.0);
        assert!(a > 0.3 && a < 0.45, "amplitude {a}");
    }
}
