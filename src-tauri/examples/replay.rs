//! Replays a recorded I/Q file through our digital chain into dsd-neo and reports
//! decode quality. Used to tune the decoder input without a live transmitter:
//!   cargo run --example replay -- <iq_file> <vfo_offset_hz> [input_scale] [out.wav]
//!
//! Prints sync/voice counts and dsd-neo's error totals; optionally writes the decoded
//! voice (8 kHz stereo s16) to a WAV file for listening.

use sdr_play_lib::decoder;
use sdr_play_lib::dsp::demod::{Demodulator, Mode};
use sdr_play_lib::dsp::{self, Complex32};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        return Err("usage: replay <iq_file> <vfo_offset_hz> [input_scale] [out.wav]".into());
    }
    let raw = std::fs::read(&args[0]).map_err(|e| e.to_string())?;
    let offset: f64 = args[1].parse().map_err(|e| format!("offset: {e}"))?;
    let scale: f32 = args.get(2).map(|s| s.parse().unwrap()).unwrap_or(26_000.0);
    let wav_out = args.get(3).cloned();

    let exe = decoder::find_executable().ok_or("dsd-neo not found")?;
    // REPLAY_DSD_ARGS overrides the decoder selection, e.g. "-f1" (P25) or "-fs" (DMR).
    let mode_args: Vec<String> = std::env::var("REPLAY_DSD_ARGS")
        .map(|s| s.split_whitespace().map(String::from).collect())
        .unwrap_or_else(|_| vec!["-fa".into()]);
    let mut child = Command::new(&exe)
        .args(&mode_args)
        .args(["-i", "-", "-s", "48000", "-o", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();

    let err_thread = std::thread::spawn(move || {
        BufReader::new(stderr)
            .lines()
            .map_while(Result::ok)
            .collect::<Vec<String>>()
    });
    let out_thread = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = stdout.read_to_end(&mut v);
        v
    });

    // Demodulate the whole file and stream PCM16 into dsd-neo.
    let mut demod = Demodulator::new(Mode::Digital, 2_400_000, offset);
    let mut iq: Vec<Complex32> = Vec::new();
    let mut audio = Vec::new();
    let mut powers = Vec::new();
    let mut peak = 0f32;
    // REPLAY_DUMP_WAV=<path>: also write the exact PCM fed to the decoder (48k mono).
    let mut dump: Vec<u8> = Vec::new();
    let dump_path = std::env::var("REPLAY_DUMP_WAV").ok();
    let mut dsp_time = std::time::Duration::ZERO;
    let mut spectrum = sdr_play_lib::dsp::spectrum::SpectrumAnalyzer::new(2048);
    for chunk in raw.chunks(65536) {
        let t = std::time::Instant::now();
        dsp::u8_iq_to_complex(chunk, &mut iq);
        spectrum.process(&iq);
        let (p, _) = demod.process(&iq, &mut audio);
        dsp_time += t.elapsed();
        powers.push(p);
        let mut bytes = Vec::with_capacity(audio.len() * 2);
        for v in &audio {
            let s = (v * scale).clamp(-32768.0, 32767.0);
            peak = peak.max(s.abs());
            bytes.extend_from_slice(&(s as i16).to_le_bytes());
        }
        stdin.write_all(&bytes).map_err(|e| e.to_string())?;
        if dump_path.is_some() {
            dump.extend_from_slice(&bytes);
        }
    }
    if let Some(p) = &dump_path {
        write_wav(p, &dump, 48_000, 1).map_err(|e| e.to_string())?;
        println!("dumped decoder input to {p}");
    }
    drop(stdin);
    let secs = raw.len() as f64 / 2.0 / 2.4e6;
    println!(
        "dsp: {:.2} s for {:.2} s of signal ({:.0}% of real time)",
        dsp_time.as_secs_f64(),
        secs,
        dsp_time.as_secs_f64() / secs * 100.0
    );
    let _ = child.wait();
    let lines = err_thread.join().unwrap();
    let pcm = out_thread.join().unwrap();

    powers.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "channel power dBFS: median {:.1}  max {:.1}   pcm peak {:.0}",
        powers[powers.len() / 2],
        powers[powers.len() - 1],
        peak
    );
    let count = |pat: &str| lines.iter().filter(|l| l.contains(pat)).count();
    println!(
        "sync lines: DMR {}  P25 {}  NXDN {}  YSF {}  DSTAR {}  dPMR {}",
        count("DMR"),
        count("P25"),
        count("NXDN"),
        count("YSF"),
        count("DSTAR"),
        count("dPMR")
    );
    println!("voice frames (VC/LDU): {}", count(" VC") + count("LDU"));
    println!("decoded audio: {:.2} s", pcm.len() as f64 / 4.0 / 8000.0);
    for l in lines
        .iter()
        .filter(|l| l.contains("Total") || l.contains("TGT=") || l.contains("Group"))
        .take(12)
    {
        println!("  | {}", strip_ansi(l));
    }

    if let Some(path) = wav_out {
        write_wav(&path, &pcm, 8000, 2).map_err(|e| e.to_string())?;
        println!("wrote {path}");
    }
    Ok(())
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut esc = false;
    for c in s.chars() {
        match (esc, c) {
            (false, '\x1b') => esc = true,
            (true, 'm') => esc = false,
            (true, _) => {}
            (false, c) => out.push(c),
        }
    }
    out
}

fn write_wav(path: &str, pcm: &[u8], rate: u32, channels: u16) -> std::io::Result<()> {
    let mut f = std::fs::File::create(path)?;
    let len = pcm.len() as u32;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + len).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&channels.to_le_bytes())?;
    f.write_all(&rate.to_le_bytes())?;
    f.write_all(&(rate * channels as u32 * 2).to_le_bytes())?;
    f.write_all(&(channels * 2).to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&len.to_le_bytes())?;
    f.write_all(pcm)
}
