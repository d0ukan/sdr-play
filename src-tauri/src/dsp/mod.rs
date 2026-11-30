//! Signal processing building blocks.

pub mod agc;
pub mod demod;
pub mod filter;
pub mod nco;
pub mod spectrum;

pub use rustfft::num_complex::Complex32;

/// Removes the receiver's own DC offset (LO leakage: the spike at the centre of
/// the spectrum). Tracks the per-block mean, so it settles within a few blocks
/// after a retune; real signals are never tuned onto DC, so nothing is lost.
#[derive(Default)]
pub struct DcBlocker {
    mean: Complex32,
    primed: bool,
}

impl DcBlocker {
    const ALPHA: f32 = 0.3;

    pub fn process(&mut self, iq: &mut [Complex32]) {
        if iq.is_empty() {
            return;
        }
        let m = iq.iter().sum::<Complex32>() / iq.len() as f32;
        if self.primed {
            self.mean += (m - self.mean) * Self::ALPHA;
        } else {
            self.mean = m;
            self.primed = true;
        }
        let d = self.mean;
        iq.iter_mut().for_each(|s| *s -= d);
    }
}

/// Converts interleaved unsigned 8-bit I/Q (RTL-SDR native format) into
/// normalized complex samples in [-1, 1]. `out` is cleared first.
pub fn u8_iq_to_complex(raw: &[u8], out: &mut Vec<Complex32>) {
    out.clear();
    out.extend(
        raw.chunks_exact(2)
            .map(|p| Complex32::new((p[0] as f32 - 127.5) / 127.5, (p[1] as f32 - 127.5) / 127.5)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dc_blocker_removes_offset_keeps_tone() {
        let mut dc = DcBlocker::default();
        let n = 16384;
        let mut iq: Vec<Complex32> = (0..n)
            .map(|i| {
                let ph = 2.0 * std::f32::consts::PI * 0.05 * i as f32;
                Complex32::new(0.2 + 0.1 * ph.cos(), -0.1 + 0.1 * ph.sin())
            })
            .collect();
        dc.process(&mut iq);
        let mean = iq.iter().sum::<Complex32>() / n as f32;
        assert!(mean.norm() < 1e-3, "{mean}");
        assert!((iq[0].norm() - 0.1).abs() < 1e-3);
    }
}
