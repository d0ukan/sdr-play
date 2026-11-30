//! Averaged power spectrum (FFT) for the spectrum/waterfall display.

use super::Complex32;
use rustfft::{Fft, FftPlanner};
use std::f32::consts::PI;
use std::sync::Arc;

pub struct SpectrumAnalyzer {
    size: usize,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// 1 / (sum of window)^2: makes a full-scale tone read 0 dBFS.
    norm: f32,
    buf: Vec<Complex32>,
    scratch: Vec<Complex32>,
    acc: Vec<f32>,
    count: u32,
    /// Samples carried over from the previous block (less than `size`).
    pending: Vec<Complex32>,
}

impl SpectrumAnalyzer {
    pub fn new(size: usize) -> Self {
        let fft = FftPlanner::new().plan_fft_forward(size);
        let window = blackman_harris(size);
        let sum: f32 = window.iter().sum();
        let scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
        Self {
            size,
            fft,
            norm: 1.0 / (sum * sum),
            window,
            buf: vec![Complex32::default(); size],
            scratch,
            acc: vec![0.0; size],
            count: 0,
            pending: Vec::with_capacity(size),
        }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    /// Discards everything accumulated so far (e.g. after retuning).
    pub fn reset(&mut self) {
        self.acc.iter_mut().for_each(|v| *v = 0.0);
        self.count = 0;
        self.pending.clear();
    }

    /// Feeds samples; every full FFT window is added to the running average.
    pub fn process(&mut self, mut samples: &[Complex32]) {
        if !self.pending.is_empty() {
            let need = self.size - self.pending.len();
            let take = need.min(samples.len());
            self.pending.extend_from_slice(&samples[..take]);
            samples = &samples[take..];
            if self.pending.len() == self.size {
                let block = std::mem::take(&mut self.pending);
                self.accumulate(&block);
                self.pending = block;
                self.pending.clear();
            }
        }
        let mut chunks = samples.chunks_exact(self.size);
        for chunk in &mut chunks {
            self.accumulate(chunk);
        }
        self.pending.extend_from_slice(chunks.remainder());
    }

    fn accumulate(&mut self, chunk: &[Complex32]) {
        for ((dst, s), w) in self.buf.iter_mut().zip(chunk).zip(&self.window) {
            *dst = s * w;
        }
        self.fft
            .process_with_scratch(&mut self.buf, &mut self.scratch);
        for (a, v) in self.acc.iter_mut().zip(&self.buf) {
            *a += v.norm_sqr();
        }
        self.count += 1;
    }

    /// Returns the averaged spectrum in dBFS, DC centered (lowest frequency first),
    /// and resets the average. `None` if no window has been processed yet.
    pub fn take_db(&mut self) -> Option<Vec<f32>> {
        if self.count == 0 {
            return None;
        }
        let scale = self.norm / self.count as f32;
        let half = self.size / 2;
        let out = (0..self.size)
            .map(|i| {
                let p = self.acc[(i + half) % self.size] * scale;
                10.0 * (p + 1e-20).log10()
            })
            .collect();
        self.acc.iter_mut().for_each(|v| *v = 0.0);
        self.count = 0;
        Some(out)
    }
}

fn blackman_harris(n: usize) -> Vec<f32> {
    let (a0, a1, a2, a3) = (0.35875, 0.48829, 0.14128, 0.01168);
    let m = (n - 1) as f32;
    (0..n)
        .map(|i| {
            let x = 2.0 * PI * i as f32 / m;
            a0 - a1 * x.cos() + a2 * (2.0 * x).cos() - a3 * (3.0 * x).cos()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_lands_in_expected_bin_at_0dbfs() {
        let n = 1024;
        let mut sa = SpectrumAnalyzer::new(n);
        // Tone at +1/8 of the sample rate -> bin n/2 + n/8 after centering.
        let samples: Vec<Complex32> = (0..n * 4)
            .map(|i| Complex32::from_polar(1.0, 2.0 * PI * i as f32 / 8.0))
            .collect();
        sa.process(&samples);
        let db = sa.take_db().unwrap();
        let (peak, val) = db
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap();
        assert_eq!(peak, n / 2 + n / 8);
        assert!(val.abs() < 0.5, "peak {val} dBFS");
    }

    #[test]
    fn partial_blocks_are_carried_over() {
        let mut sa = SpectrumAnalyzer::new(256);
        let s = vec![Complex32::new(0.1, 0.0); 100];
        sa.process(&s);
        assert!(sa.take_db().is_none());
        sa.process(&s);
        sa.process(&s);
        assert!(sa.take_db().is_some());
    }
}
