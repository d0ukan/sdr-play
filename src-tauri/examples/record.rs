//! Records raw RTL-SDR I/Q (u8 interleaved, 2.4 MS/s) to a file for offline testing:
//!   cargo run --example record -- <center_hz> <seconds> <out_file> [gain_tenths_db]
//! Uses the same async stream as the app and reports any lost samples.

use sdr_play_lib::device::RtlSdr;
use std::io::Write;
use std::time::{Duration, Instant};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        return Err("usage: record <center_hz> <seconds> <out_file> [gain_tenths_db]".into());
    }
    let center: u32 = args[0].parse().map_err(|e| format!("center: {e}"))?;
    let secs: u64 = args[1].parse().map_err(|e| format!("seconds: {e}"))?;
    let out = &args[2];
    let gain: Option<i32> = args.get(3).map(|s| s.parse().unwrap());

    let mut dev = RtlSdr::open(0)?;
    dev.set_sample_rate(2_400_000)?;
    dev.set_center_freq(center)?;
    dev.set_ppm(0)?;
    dev.set_gain(gain)?;

    let mut file = std::io::BufWriter::new(std::fs::File::create(out).map_err(|e| e.to_string())?);
    let stream = dev.start_stream(32, 65536, 256)?;
    let start = Instant::now();
    let end = start + Duration::from_secs(secs);
    let mut total = 0usize;
    println!(
        "recording {secs} s at {:.4} MHz -> {out}",
        center as f64 / 1e6
    );
    while Instant::now() < end {
        let block = stream
            .recv(Duration::from_secs(2))
            .map_err(|e| format!("stream: {e}"))?;
        file.write_all(&block).map_err(|e| e.to_string())?;
        total += block.len();
    }
    let wall = start.elapsed().as_secs_f64();
    file.flush().map_err(|e| e.to_string())?;
    let got = total as f64 / 2.0 / 2.4e6;
    println!(
        "done: {:.1} MB, {got:.2} s of samples in {wall:.2} s wall ({:+.2}%), dropped samples: {}",
        total as f64 / 1e6,
        (got / wall - 1.0) * 100.0,
        stream.dropped_samples()
    );
    Ok(())
}
