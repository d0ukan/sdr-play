//! Numerically controlled oscillator: shifts a signal at `offset_hz` down to 0 Hz.

use super::Complex32;
use std::f64::consts::PI;

pub struct Mixer {
    rate: f64,
    phasor: Complex32,
    step: Complex32,
}

impl Mixer {
    pub fn new(rate: u32, offset_hz: f64) -> Self {
        let mut m = Self {
            rate: rate as f64,
            phasor: Complex32::new(1.0, 0.0),
            step: Complex32::new(1.0, 0.0),
        };
        m.set_offset(offset_hz);
        m
    }

    pub fn set_offset(&mut self, offset_hz: f64) {
        let w = -2.0 * PI * offset_hz / self.rate;
        self.step = Complex32::new(w.cos() as f32, w.sin() as f32);
    }

    pub fn process(&mut self, buf: &mut [Complex32]) {
        for s in buf.iter_mut() {
            *s *= self.phasor;
            self.phasor *= self.step;
        }
        // Renormalize once per block to stop amplitude drift.
        self.phasor /= self.phasor.norm();
    }
}
