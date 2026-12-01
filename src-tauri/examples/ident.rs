//! Runs signal identification over an I/Q recording.
//! Usage: cargo run --release --example ident -- <file.iq> [mode]
//! File name: <center_hz>_<vfo_offset_hz>_<unix>.iq (u8 I/Q, 2.4 MS/s).

use sdr_play_lib::dsp::{
    self,
    demod::{Demodulator, Mode},
};
use sdr_play_lib::ident::{diagnose, Analyzer};
use std::io::Read;

fn main() {
    let path = std::env::args().nth(1).expect("usage: ident <file.iq>");
    let name = std::path::Path::new(&path)
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let parts: Vec<&str> = name.split('_').collect();
    let center: i64 = parts[0].parse().unwrap();
    let offset: i64 = parts[1].parse().unwrap();
    println!("{:.5} MHz", (center + offset) as f64 / 1e6);
    let mut demod = Demodulator::new(Mode::Nfm, 2_400_000, offset as f64);
    let mut an = Analyzer::new(demod.if_rate(), 0.5);
    let debug = std::env::var("IDENT_DEBUG").is_ok();
    let mut chunk: Vec<sdr_play_lib::dsp::Complex32> = Vec::new();
    let mut f = std::fs::File::open(&path).unwrap();
    let mut raw = vec![0u8; 65536];
    let (mut iq, mut audio) = (Vec::new(), Vec::new());
    let mut t = 0.0;
    loop {
        let n = f.read(&mut raw).unwrap();
        if n < 2 {
            break;
        }
        dsp::u8_iq_to_complex(&raw[..n & !1], &mut iq);
        demod.process(&iq, &mut audio);
        t += iq.len() as f64 / 2.4e6;
        if debug {
            chunk.extend_from_slice(demod.if_samples());
            if chunk.len() >= demod.if_rate() as usize / 2 {
                println!("   {}", diagnose(&chunk, demod.if_rate() as f32));
                chunk.clear();
            }
        }
        if let Some(id) = an.push(demod.if_samples()) {
            println!(
                "{t:6.1}s  {:<26} {:>4} bw {:>6.0} Hz  snr {:>4.0} dB  rate {:?}  lv {:?}  dev {:?}  tdma {}  ctcss {:?}  {}",
                id.label, id.family, id.bandwidth_hz, id.snr_db, id.symbol_rate, id.levels,
                id.deviation_hz.map(|d| d.round()), id.tdma, id.ctcss_hz, id.note
            );
        }
    }
}
