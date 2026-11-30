//! Hardware smoke test without the UI:
//!   cargo run --example probe -- [center_hz] [vfo_offset_hz] [nfm|am|wfm] [seconds] [audio]
//! Opens device 0, streams, and prints spectrum and channel statistics.
//! Pass `audio` as the last argument to also play the demodulated sound.

use sdr_play_lib::device::{list_devices, RtlSdr};
use sdr_play_lib::dsp::demod::Mode;
use sdr_play_lib::engine::{Engine, EngineConfig};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let center: u32 = args
        .first()
        .map(|s| s.parse().unwrap())
        .unwrap_or(100_000_000);
    let offset: i32 = args.get(1).map(|s| s.parse().unwrap()).unwrap_or(0);
    let mode = match args.get(2).map(String::as_str) {
        Some("am") => Mode::Am,
        Some("wfm") => Mode::Wfm,
        Some("digital") => Mode::Digital,
        _ => Mode::Nfm,
    };
    let secs: u64 = args.get(3).map(|s| s.parse().unwrap()).unwrap_or(3);
    let audio = args.get(4).is_some_and(|s| s == "audio");

    println!("devices: {:?}", list_devices());
    let dev = RtlSdr::open(0)?;
    println!("tuner: {}", dev.tuner_name());

    let frames = Arc::new(Mutex::new(Vec::new()));
    let sink = frames.clone();
    let cfg = EngineConfig {
        center_hz: center,
        vfo_offset_hz: offset,
        mode,
        audio,
        ..Default::default()
    };
    let engine = Engine::start(
        dev,
        cfg,
        Box::new(move |f| sink.lock().unwrap().push(f)),
        Box::new(|e, fatal| eprintln!("{}: {e}", if fatal { "error" } else { "warning" })),
        std::sync::Arc::new(|ev| {
            if let sdr_play_lib::decoder::ApiEvent::Calls(calls) = ev {
                println!("calls: {calls:?}");
            }
        }),
        Box::new(|_| {}),
    )?;
    std::thread::sleep(Duration::from_secs(secs));
    drop(engine);

    let frames = frames.lock().unwrap();
    println!(
        "frames: {} ({:.1} fps)",
        frames.len(),
        frames.len() as f64 / secs as f64
    );
    if let Some(f) = frames.last() {
        let mut sorted = f.bins_db.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "spectrum dBFS: floor {:.1}  max {:.1}",
            sorted[sorted.len() / 5],
            sorted[sorted.len() - 1]
        );
        println!(
            "channel @ {:.4} MHz ({mode:?}): {:.1} dBFS, squelch open: {}",
            (f.center_hz as f64 + f.vfo_offset_hz as f64) / 1e6,
            f.channel_db,
            f.squelch_open
        );
    }
    Ok(())
}
