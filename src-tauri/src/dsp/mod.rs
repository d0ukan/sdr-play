//! Signal processing building blocks.

pub mod agc;
pub mod demod;
pub mod filter;
pub mod nco;
pub mod spectrum;

pub use rustfft::num_complex::Complex32;

/// Converts interleaved unsigned 8-bit I/Q (RTL-SDR native format) into
/// normalized complex samples in [-1, 1]. `out` is cleared first.
pub fn u8_iq_to_complex(raw: &[u8], out: &mut Vec<Complex32>) {
    out.clear();
    out.extend(
        raw.chunks_exact(2)
            .map(|p| Complex32::new((p[0] as f32 - 127.5) / 127.5, (p[1] as f32 - 127.5) / 127.5)),
    );
}
