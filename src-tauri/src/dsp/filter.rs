//! FIR low-pass design and decimation.

use std::f32::consts::PI;
use std::ops::{Add, Mul};

/// Windowed-sinc (Blackman) low-pass. `cutoff` is in cycles/sample (0..0.5).
/// Taps are normalized to unity DC gain.
pub fn lowpass(num_taps: usize, cutoff: f32) -> Vec<f32> {
    let m = (num_taps - 1) as f32;
    let mut taps: Vec<f32> = (0..num_taps)
        .map(|i| {
            let x = i as f32 - m / 2.0;
            let sinc = if x == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * PI * cutoff * x).sin() / (PI * x)
            };
            let w = 0.42 - 0.5 * (2.0 * PI * i as f32 / m).cos()
                + 0.08 * (4.0 * PI * i as f32 / m).cos();
            sinc * w
        })
        .collect();
    let sum: f32 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t /= sum);
    taps
}

pub trait Sample: Copy + Default + Add<Output = Self> + Mul<f32, Output = Self> {}
impl<T: Copy + Default + Add<Output = T> + Mul<f32, Output = T>> Sample for T {}

/// Low-pass filter + keep every `factor`-th output. Streams across block boundaries.
pub struct FirDecimator<T: Sample> {
    taps: Vec<f32>,
    factor: usize,
    hist: Vec<T>,
}

impl<T: Sample> FirDecimator<T> {
    pub fn new(taps: Vec<f32>, factor: usize) -> Self {
        assert!(factor >= 1 && !taps.is_empty());
        let hist = vec![T::default(); taps.len() - 1];
        Self { taps, factor, hist }
    }

    pub fn process(&mut self, input: &[T], out: &mut Vec<T>) {
        self.hist.extend_from_slice(input);
        let n = self.taps.len();
        let mut s = 0;
        while s + n <= self.hist.len() {
            let window = &self.hist[s..s + n];
            let mut acc = T::default();
            for (x, t) in window.iter().zip(&self.taps) {
                acc = acc + *x * *t;
            }
            out.push(acc);
            s += self.factor;
        }
        self.hist.drain(..s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimates_and_passes_dc() {
        let mut d = FirDecimator::<f32>::new(lowpass(31, 0.1), 4);
        let mut out = Vec::new();
        for _ in 0..10 {
            d.process(&[1.0; 100], &mut out);
        }
        // ~1000/4 outputs, settled ones equal 1.0
        assert!((out.len() as i32 - 250).abs() <= 8, "{}", out.len());
        assert!((out.last().unwrap() - 1.0).abs() < 1e-3);
    }

    #[test]
    fn rejects_stopband() {
        let mut d = FirDecimator::<f32>::new(lowpass(101, 0.05), 1);
        let tone: Vec<f32> = (0..4000)
            .map(|i| (2.0 * PI * 0.3 * i as f32).sin())
            .collect();
        let mut out = Vec::new();
        d.process(&tone, &mut out);
        let peak = out[200..].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak < 1e-3, "{peak}");
    }
}
