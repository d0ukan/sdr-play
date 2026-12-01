//! Headless scanner test:
//!   cargo run --example scan -- <start_hz> <end_hz> [seconds] [threshold_db]
//! Sweeps the band with the engine's scanner and prints hits, holds and sweep times.

use sdr_play_lib::device::RtlSdr;
use sdr_play_lib::dsp::demod::Mode;
use sdr_play_lib::engine::{Command, Engine, EngineConfig, ScanEvent};
use sdr_play_lib::scanner::ScanConfig;
use std::time::Duration;

fn main() -> Result<(), String> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let start: u32 = a
        .first()
        .ok_or("start_hz")?
        .parse()
        .map_err(|e| format!("{e}"))?;
    let end: u32 = a
        .get(1)
        .ok_or("end_hz")?
        .parse()
        .map_err(|e| format!("{e}"))?;
    let secs: u64 = a.get(2).map(|s| s.parse().unwrap()).unwrap_or(10);
    let thr: f32 = a.get(3).map(|s| s.parse().unwrap()).unwrap_or(10.0);

    let dev = RtlSdr::open(0)?;
    let cfg = EngineConfig {
        center_hz: start,
        mode: Mode::Nfm,
        audio: false,
        ..Default::default()
    };
    let t0 = std::time::Instant::now();
    let engine = Engine::start(
        dev,
        cfg,
        Box::new(|_| {}),
        Box::new(|e, fatal| eprintln!("{}: {e}", if fatal { "error" } else { "warning" })),
        std::sync::Arc::new(|_| {}),
        Box::new(move |ev| match ev {
            ScanEvent::Status { state, freq_hz } if state != "sweeping" => {
                println!(
                    "{:6.2}s {state} {:.4} MHz",
                    t0.elapsed().as_secs_f64(),
                    freq_hz as f64 / 1e6
                )
            }
            ScanEvent::Hits { hits } => println!(
                "{:6.2}s hits: {}",
                t0.elapsed().as_secs_f64(),
                hits.iter()
                    .map(|h| format!("{:.4} (+{:.0} dB)", h.freq_hz as f64 / 1e6, h.level_db))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            ScanEvent::Sweep { duration_ms } => println!(
                "{:6.2}s sweep done in {duration_ms} ms",
                t0.elapsed().as_secs_f64()
            ),
            _ => {}
        }),
    )?;
    engine.send(Command::StartScan(ScanConfig {
        start_hz: start,
        end_hz: end,
        raster_hz: 12_500,
        threshold_db: thr,
        hang_ms: 2000,
        skip_carriers: true,
        undecoded: Default::default(),
        channels: Vec::new(),
    }))?;
    std::thread::sleep(Duration::from_secs(secs));
    Ok(())
}
