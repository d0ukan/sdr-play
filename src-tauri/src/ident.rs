//! Signal identification: measures a channel's physical signature (bandwidth,
//! envelope, FSK levels, symbol rate, deviation, TDMA bursts, sub-audible tones)
//! and names the most likely radio system. Analysis only; nothing is decoded.

use crate::dsp::filter::{lowpass, FirDecimator};
use crate::dsp::Complex32;
use rustfft::FftPlanner;
use serde::Serialize;
use std::f32::consts::PI;

/// Rate the analysis runs at after channel filtering.
const RATE: f32 = 48_000.0;
/// FSK symbol rates worth testing (radio systems in use).
const FSK_RATES: [f32; 8] = [
    512.0, 1200.0, 2400.0, 3600.0, 4800.0, 6000.0, 9600.0, 2000.0,
];
/// PSK symbol rates: P25 LSM/CQPSK, P25 Phase 2 TDMA, TETRA.
const PSK_RATES: [f32; 3] = [4800.0, 6000.0, 18_000.0];
const CTCSS: [f32; 50] = [
    67.0, 69.3, 71.9, 74.4, 77.0, 79.7, 82.5, 85.4, 88.5, 91.5, 94.8, 97.4, 100.0, 103.5, 107.2,
    110.9, 114.8, 118.8, 123.0, 127.3, 131.8, 136.5, 141.3, 146.2, 150.0, 151.4, 156.7, 159.8,
    162.2, 165.5, 167.9, 171.3, 173.8, 177.3, 179.9, 183.5, 186.2, 189.9, 192.8, 196.6, 199.5,
    203.5, 206.5, 210.7, 218.1, 225.7, 229.1, 233.6, 241.8, 250.3,
];

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Ident {
    /// What it most likely is, e.g. "DMR", "Analog FM", "TETRA".
    pub label: String,
    /// "fm" | "am" | "fsk" | "psk" | "carrier" | "none"
    pub family: String,
    /// Width holding most of the signal's power, Hz.
    pub bandwidth_hz: f32,
    pub snr_db: f32,
    pub symbol_rate: Option<f32>,
    /// FSK levels (2 or 4).
    pub levels: Option<u8>,
    /// Outer FSK / peak FM deviation, Hz.
    pub deviation_hz: Option<f32>,
    /// Transmits in time slots (bursts), like DMR.
    pub tdma: bool,
    pub ctcss_hz: Option<f32>,
    /// Where the signal's centre is relative to the tuned frequency, Hz.
    pub offset_hz: f32,
    /// Extra detail for the user (alternatives, data tones).
    pub note: String,
}

impl Ident {
    fn none(snr: f32, bw: f32) -> Self {
        Self {
            label: "Sinyal yok".into(),
            family: "none".into(),
            bandwidth_hz: bw,
            snr_db: snr,
            symbol_rate: None,
            levels: None,
            deviation_hz: None,
            tdma: false,
            ctcss_hz: None,
            offset_hz: 0.0,
            note: String::new(),
        }
    }
}

/// Receives identification results (engine thread).
#[derive(Clone)]
pub struct IdentSink(pub std::sync::Arc<dyn Fn(Ident) + Send + Sync>);

impl std::fmt::Debug for IdentSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IdentSink")
    }
}

/// Collects IF samples (VFO at DC) and analyses them in chunks. Reports the label
/// most of the last few chunks agree on, so a key-up transient does not flicker.
pub struct Analyzer {
    if_rate: f32,
    buf: Vec<Complex32>,
    need: usize,
    recent: Vec<Ident>,
}

impl Analyzer {
    /// `seconds` of signal per analysis.
    pub fn new(if_rate: u32, seconds: f32) -> Self {
        Self {
            if_rate: if_rate as f32,
            buf: Vec::new(),
            need: (if_rate as f32 * seconds) as usize,
            recent: Vec::new(),
        }
    }

    /// Forget collected samples (after a retune).
    pub fn reset(&mut self) {
        self.buf.clear();
        self.recent.clear();
    }

    pub fn push(&mut self, iq: &[Complex32]) -> Option<Ident> {
        self.buf.extend_from_slice(iq);
        if self.buf.len() < self.need {
            return None;
        }
        let r = analyze(&self.buf, self.if_rate);
        self.buf.clear();
        if r.family == "none" {
            self.recent.clear();
            return Some(r);
        }
        self.recent.push(r);
        if self.recent.len() > 3 {
            self.recent.remove(0);
        }
        let votes = |l: &str| self.recent.iter().filter(|x| x.label == l).count();
        let best = self
            .recent
            .iter()
            .rev()
            .max_by_key(|x| votes(&x.label))
            .cloned();
        best
    }
}

/// Analyses IF samples centred on the channel.
pub fn analyze(iq: &[Complex32], if_rate: f32) -> Ident {
    let (bw, snr, centre) = bandwidth(iq, if_rate);
    if snr < 6.0 {
        return Ident::none(snr, bw);
    }
    // Move the signal's own centre to DC: radios are often a few kHz off the dial.
    let shifted = shift(iq, -centre, if_rate);
    let iq = &shifted[..];
    // Channel filter wide enough for the signal, then down to 48 kHz.
    let cutoff = (bw * 0.6).clamp(3_000.0, 16_000.0);
    let factor = (if_rate / RATE).round().max(1.0) as usize;
    let mut dec = FirDecimator::new(lowpass(127, cutoff / if_rate), factor);
    let mut x = Vec::new();
    dec.process(iq, &mut x);
    let x = &x[64.min(x.len())..]; // filter start-up

    let (segs, tdma) = bursts(x);
    let on_len: usize = segs.iter().map(|(_, v)| v.len()).sum();
    if on_len < (RATE * 0.05) as usize {
        return Ident::none(snr, bw);
    }
    let env: Vec<f32> = segs
        .iter()
        .flat_map(|(_, v)| v.iter().map(|s| s.norm()))
        .collect();
    let mean = env.iter().sum::<f32>() / env.len() as f32;
    let cv = (env.iter().map(|a| (a - mean).powi(2)).sum::<f32>() / env.len() as f32).sqrt()
        / mean.max(1e-12);

    let mut id = Ident::none(snr, bw);
    id.tdma = tdma;
    id.offset_hz = centre;

    // Instantaneous frequency (Hz) per burst, carrier offset removed. Indices are
    // kept so symbol timing stays coherent across bursts and seams never count.
    let mut f: Vec<(usize, f32)> = Vec::new();
    let mut g: Vec<(usize, f32)> = Vec::new();
    for (start, v) in &segs {
        let first = f.len();
        for (i, w) in v.windows(2).enumerate() {
            f.push((
                start + i + 1,
                (w[1] * w[0].conj()).arg() * RATE / (2.0 * PI),
            ));
        }
        for k in first + 1..f.len() {
            g.push((f[k].0, (f[k].1 - f[k - 1].1).powi(2)));
        }
    }
    let off = median(&f.iter().map(|p| p.1).collect::<Vec<_>>());
    f.iter_mut().for_each(|p| p.1 -= off);
    let fv: Vec<f32> = f.iter().map(|p| p.1).collect();
    let dev = percentile(&fv.iter().map(|v| v.abs()).collect::<Vec<_>>(), 0.97);

    if bw < 1_500.0 && dev < 400.0 {
        id.family = "carrier".into();
        id.label = "TaÅŸÄ±yÄ±cÄ± (modÃ¼lasyonsuz)".into();
        id.note = "Sabit sinyal: parazit, iÅŸaret ya da boÅŸta bir verici olabilir".into();
        return id;
    }

    // Phase modulation (TETRA, P25 LSM/Phase 2): envelope varies with the symbols.
    if cv > 0.22 {
        let pw: Vec<(usize, f32)> = segs
            .iter()
            .flat_map(|(start, v)| {
                v.iter()
                    .enumerate()
                    .map(move |(i, s)| (start + i, s.norm_sqr()))
            })
            .collect();
        if let Some((rate, score)) = best_rate(&pw, &PSK_RATES) {
            if score > 0.08 {
                id.family = "psk".into();
                id.symbol_rate = Some(rate);
                id.label = match rate as u32 {
                    18_000 => "TETRA".into(),
                    6000 => "P25 Faz 2 (TDMA)".into(),
                    _ => "P25 Faz 1 (LSM/simulcast)".into(),
                };
                if rate as u32 == 18_000 && !(15_000.0..=30_000.0).contains(&bw) {
                    id.note = "Bant geniÅŸliÄŸi TETRA iÃ§in alÄ±ÅŸÄ±lmadÄ±k".into();
                }
                return id;
            }
        }
        if cv > 0.3 && dev < 1_500.0 {
            id.family = "am".into();
            id.label = "AM".into();
            return id;
        }
    }

    // FSK: sampled once per symbol, the frequency falls into a few sharp levels.
    if let Some(fit) = fsk_fit(&f) {
        id.family = "fsk".into();
        id.symbol_rate = Some(fit.rate);
        id.levels = Some(fit.levels);
        id.deviation_hz = Some(fit.deviation);
        let (label, note) = name_fsk(fit.levels, fit.rate, fit.deviation, tdma, bw);
        id.label = label;
        id.note = note;
        return id;
    }
    let _ = &g;

    // Analog FM: speech-like frequency changes, maybe a sub-audible tone or data tones.
    if bw < 60_000.0 && dev > 12_000.0 {
        return Ident::none(snr, bw); // wide random frequency jumps: noise, not a signal
    }
    id.family = "fm".into();
    id.deviation_hz = Some(dev);
    id.label = if bw > 60_000.0 {
        "GeniÅŸ FM (yayÄ±n)".into()
    } else {
        "Analog FM".into()
    };
    id.ctcss_hz = ctcss(&fv);
    let tone = |hz: f32| goertzel(&fv, hz);
    let total = fv.iter().map(|v| v * v).sum::<f32>().max(1e-12);
    let afsk = (tone(1200.0) + tone(2200.0)) / total;
    if afsk > 0.25 {
        id.note = "Veri tonlarÄ±: AFSK 1200 (APRS / paket)".into();
    }
    id
}

/// Internal measurements behind [`analyze`], for tuning the rules on recordings.
pub fn diagnose(iq: &[Complex32], if_rate: f32) -> String {
    let (bw, snr, centre) = bandwidth(iq, if_rate);
    let shifted = shift(iq, -centre, if_rate);
    let iq = &shifted[..];
    let cutoff = (bw * 0.6).clamp(3_000.0, 16_000.0);
    let factor = (if_rate / RATE).round().max(1.0) as usize;
    let mut dec = FirDecimator::new(lowpass(127, cutoff / if_rate), factor);
    let mut x = Vec::new();
    dec.process(iq, &mut x);
    let x = &x[64.min(x.len())..];
    let (segs, tdma) = bursts(x);
    let lens: Vec<usize> = segs
        .iter()
        .map(|s| s.1.len() * 1000 / RATE as usize)
        .collect();
    let env: Vec<f32> = segs
        .iter()
        .flat_map(|(_, v)| v.iter().map(|s| s.norm()))
        .collect();
    let mean = env.iter().sum::<f32>() / env.len().max(1) as f32;
    let cv = (env.iter().map(|a| (a - mean).powi(2)).sum::<f32>() / env.len().max(1) as f32).sqrt()
        / mean.max(1e-12);
    let mut f: Vec<(usize, f32)> = Vec::new();
    let mut g: Vec<(usize, f32)> = Vec::new();
    for (start, v) in &segs {
        let first = f.len();
        for (i, w) in v.windows(2).enumerate() {
            f.push((
                start + i + 1,
                (w[1] * w[0].conj()).arg() * RATE / (2.0 * PI),
            ));
        }
        for k in first + 1..f.len() {
            g.push((f[k].0, (f[k].1 - f[k - 1].1).powi(2)));
        }
    }
    let off = median(&f.iter().map(|p| p.1).collect::<Vec<_>>());
    f.iter_mut().for_each(|p| p.1 -= off);
    let mut rates: Vec<f32> = vec![
        1200.0, 2000.0, 2400.0, 3200.0, 3600.0, 4000.0, 4800.0, 6000.0, 7200.0, 8000.0, 9600.0,
        12000.0, 16000.0, 18000.0,
    ];
    rates.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let score =
        |series: &[(usize, f32)], r: f32| best_rate(series, &[r]).map(|x| x.1).unwrap_or(0.0);
    let fsk: Vec<String> = rates
        .iter()
        .map(|&r| format!("{}:{:.2}", r, score(&g, r)))
        .collect();
    let pw: Vec<(usize, f32)> = segs
        .iter()
        .flat_map(|(start, v)| {
            v.iter()
                .enumerate()
                .map(move |(i, s)| (start + i, s.norm_sqr()))
        })
        .collect();
    let psk: Vec<String> = rates
        .iter()
        .map(|&r| format!("{}:{:.2}", r, score(&pw, r)))
        .collect();
    // Histogram of frequency at symbol centres for 4800 sym/s.
    let ph = rate_phase(&g, 4800.0);
    let smp = sample_symbols(&f, RATE / 4800.0, ph);
    let mut hist = [0usize; 16];
    for v in &smp {
        let b = ((v + 4000.0) / 500.0).floor().clamp(0.0, 15.0) as usize;
        hist[b] += 1;
    }
    let fv: Vec<f32> = f.iter().map(|p| p.1).collect();
    format!(
        "centre {centre:.0} bw {bw:.0} snr {snr:.1} cutoff {cutoff:.0} | segs {} ms {:?} tdma {tdma} | cv {cv:.2} offset {off:.0} dev97 {:.0}\n   fsk {}\n   psk {}\n   hist4800(-4k..4k/500) {:?}",
        segs.len(),
        &lens[..lens.len().min(12)],
        percentile(&fv.iter().map(|v| v.abs()).collect::<Vec<_>>(), 0.97),
        fsk.join(" "),
        psk.join(" "),
        hist
    )
}

struct FskFit {
    rate: f32,
    levels: u8,
    /// Outer level, Hz from the centre.
    deviation: f32,
}

/// Spread of the clusters relative to their spacing below which levels count as sharp.
const SHARP: f32 = 0.19;

/// Finds the symbol rate and level count at which the instantaneous frequency,
/// sampled once per symbol, forms sharp levels. Analog audio never gets sharp, and
/// real symbols only look sharp at the right sampling phase.
fn fsk_fit(f: &[(usize, f32)]) -> Option<FskFit> {
    let mut fits: Vec<(f32, FskFit)> = Vec::new();
    let mut rates: Vec<f32> = FSK_RATES.iter().copied().filter(|r| *r != 2000.0).collect();
    rates.sort_by(|a, b| a.partial_cmp(b).unwrap());
    for &rate in &rates {
        let sps = RATE / rate;
        let mut sharpest = (f32::MAX, 0u8, 0f32);
        let mut worst = 0f32;
        for k in 0..8 {
            let v = sample_at(f, sps, sps * k as f32 / 8.0);
            if v.len() < 64 {
                continue;
            }
            for levels in [4u8, 2] {
                let (c, sigma) = kmeans1(&v, levels as usize);
                let spacing = (c[c.len() - 1] - c[0]) / (levels as f32 - 1.0);
                if spacing < 150.0 {
                    continue;
                }
                // 4FSK levels are evenly spaced (-3, -1, +1, +3); a slower 2FSK sampled
                // too fast shows two outer levels plus transition values near the middle.
                let gaps: Vec<f32> = c.windows(2).map(|w| w[1] - w[0]).collect();
                let (gmin, gmax) = gaps
                    .iter()
                    .fold((f32::MAX, 0f32), |(a, b), g| (a.min(*g), b.max(*g)));
                if levels == 4 && gmax > 1.6 * gmin {
                    continue;
                }
                let ratio = sigma / spacing;
                if levels == 4 {
                    worst = worst.max(ratio);
                }
                if ratio < sharpest.0 {
                    sharpest = (ratio, levels, (c[c.len() - 1] - c[0]) / 2.0);
                }
            }
        }
        // Sharp at one phase, smeared at another: real symbols at this rate.
        if sharpest.0 < SHARP && worst > sharpest.0 * 1.6 {
            fits.push((
                sharpest.0,
                FskFit {
                    rate,
                    levels: sharpest.1,
                    deviation: sharpest.2,
                },
            ));
        }
    }
    // The true rate gives the sharpest levels. Sub-multiples are about as sharp (every
    // k-th symbol) and win ties toward the true, higher rate; a too-high rate that only
    // passes on interpolated ramp values is clearly less sharp.
    let min = fits.iter().map(|f| f.0).fold(f32::MAX, f32::min);
    fits.into_iter()
        .filter(|f| f.0 <= min * 1.3)
        .map(|f| f.1)
        .max_by(|a, b| a.rate.partial_cmp(&b.rate).unwrap())
}

/// Frequency at sample index `phase + n * sps` (samples between bursts are skipped).
fn sample_at(f: &[(usize, f32)], sps: f32, phase: f32) -> Vec<f32> {
    let mut out = Vec::new();
    let mut last = i64::MIN;
    for &(n, v) in f {
        let k = ((n as f32 - phase) / sps).round();
        if (k * sps + phase).round() as i64 == n as i64 && k as i64 != last {
            out.push(v);
            last = k as i64;
        }
    }
    out
}

/// 1-D k-means: sorted centres and the pooled spread within clusters.
fn kmeans1(v: &[f32], k: usize) -> (Vec<f32>, f32) {
    // Start evenly spread over the range: symbol use can be very uneven (idle
    // patterns), and quantile starts would then pile up inside one busy level.
    let (lo, hi) = (percentile(v, 0.02), percentile(v, 0.98));
    let mut c: Vec<f32> = (0..k)
        .map(|i| lo + (hi - lo) * i as f32 / (k - 1).max(1) as f32)
        .collect();
    let mut sigma = 0.0;
    for _ in 0..12 {
        let mut sum = vec![0f32; k];
        let mut n = vec![0usize; k];
        let mut sq = 0f32;
        for &x in v {
            let (j, d) = c
                .iter()
                .enumerate()
                .map(|(j, cj)| (j, (x - cj).abs()))
                .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
                .unwrap();
            sum[j] += x;
            n[j] += 1;
            sq += d * d;
        }
        for j in 0..k {
            if n[j] > 0 {
                c[j] = sum[j] / n[j] as f32;
            }
        }
        sigma = (sq / v.len().max(1) as f32).sqrt();
    }
    c.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (c, sigma)
}

fn name_fsk(levels: u8, rate: f32, dev: f32, tdma: bool, bw: f32) -> (String, String) {
    let s = |a: &str, b: &str| (a.to_string(), b.to_string());
    match (levels, rate as u32) {
        (4, 4800) if tdma => s("DMR", "4FSK 4800, zaman dilimli (TDMA)"),
        (4, 4800) if dev < 2_200.0 => s(
            "DMR veya P25 Faz 1",
            "4FSK 4800, sÃ¼rekli yayÄ±n (rÃ¶le/baz olabilir)",
        ),
        (4, 4800) => s("NXDN96, YSF veya M17", "4FSK 4800, geniÅŸ sapma"),
        (4, 2400) => s("NXDN48 veya dPMR", "4FSK 2400, 6.25 kHz kanal"),
        (4, 6000) => s("P25 Faz 2 (telsiz)", "H-CPM 6000"),
        (4, r) => (format!("4FSK {r}"), "bilinmeyen dijital ses/veri".into()),
        (2, 4800) if dev < 1_800.0 => s("D-Star", "GMSK 4800"),
        (2, 512) | (2, 1200) | (2, 2400) if dev > 3_000.0 || bw > 9_000.0 => {
            s("Ã‡aÄŸrÄ± cihazÄ± (POCSAG/FLEX)", "2FSK veri")
        }
        (2, 9600) => s("9600 bps paket veri", "2FSK/G3RUH"),
        (2, r) => (format!("2FSK {r}"), "dijital veri".into()),
        (_, r) => (format!("FSK {r}"), String::new()),
    }
}

/// Bandwidth holding the signal around DC, and its SNR, from an averaged spectrum.
fn bandwidth(iq: &[Complex32], rate: f32) -> (f32, f32, f32) {
    const N: usize = 4096;
    if iq.len() < N {
        return (0.0, 0.0, 0.0);
    }
    let fft = FftPlanner::new().plan_fft_forward(N);
    let win: Vec<f32> = (0..N)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / N as f32).cos())
        .collect();
    let mut acc = vec![0f32; N];
    let mut buf = vec![Complex32::new(0.0, 0.0); N];
    let mut count = 0;
    for chunk in iq.chunks_exact(N) {
        for (b, (s, w)) in buf.iter_mut().zip(chunk.iter().zip(&win)) {
            *b = s * *w;
        }
        fft.process(&mut buf);
        for (a, b) in acc.iter_mut().zip(&buf) {
            *a += b.norm_sqr();
        }
        count += 1;
    }
    let bin_hz = rate / N as f32;
    // Index by signed frequency: k=0 is DC.
    let at =
        |hz: f32| acc[((hz / bin_hz).round() as i64).rem_euclid(N as i64) as usize] / count as f32;
    let span = (20_000.0 / bin_hz) as i64;
    let outer: Vec<f32> = (0..N as i64)
        .map(|k| if k < N as i64 / 2 { k } else { k - N as i64 })
        .filter(|k| {
            k.unsigned_abs() as f32 * bin_hz > 45_000.0
                && (k.unsigned_abs() as f32 * bin_hz) < rate * 0.42
        })
        .map(|k| acc[k.rem_euclid(N as i64) as usize] / count as f32)
        .collect();
    let floor = median(&outer).max(1e-20);
    // Signal power profile around DC (the VFO; the SDR's own DC spike is far away).
    let near: Vec<(f32, f32)> = (-span..=span)
        .map(|k| (k as f32 * bin_hz, at(k as f32 * bin_hz)))
        .collect();
    let peak = near.iter().map(|p| p.1).fold(0.0, f32::max);
    let in_band: f32 = near.iter().map(|p| (p.1 - floor).max(0.0)).sum();
    let snr = 10.0 * (peak / floor).log10();
    if in_band <= 0.0 {
        return (0.0, snr, 0.0);
    }
    // 99% of the excess power.
    let mut lo = 0usize;
    let mut hi = near.len() - 1;
    let mut cut = 0.0;
    while lo < hi && cut < 0.01 * in_band {
        let (a, b) = ((near[lo].1 - floor).max(0.0), (near[hi].1 - floor).max(0.0));
        if a <= b {
            cut += a;
            lo += 1;
        } else {
            cut += b;
            hi -= 1;
        }
    }
    (
        near[hi].0 - near[lo].0,
        snr,
        0.5 * (near[hi].0 + near[lo].0),
    )
}

/// Contiguous stretches where the signal is on (start index, samples), without the
/// ramp-up/down edges of each burst; reports slot-like bursts (TDMA).
fn bursts(x: &[Complex32]) -> (Vec<(usize, Vec<Complex32>)>, bool) {
    let w = (RATE * 0.0025) as usize; // 2.5 ms
    let pw: Vec<f32> = x
        .chunks(w)
        .map(|c| c.iter().map(|s| s.norm_sqr()).sum::<f32>() / c.len() as f32)
        .collect();
    let top = percentile(&pw, 0.9);
    let on: Vec<bool> = pw.iter().map(|p| *p > top * 0.25).collect();
    let mut segs: Vec<(usize, Vec<Complex32>)> = Vec::new();
    let mut cur: Option<(usize, Vec<Complex32>)> = None;
    for (i, c) in x.chunks(w).enumerate() {
        let inside = on[i] && i > 0 && on[i - 1] && on.get(i + 1).copied().unwrap_or(true);
        if inside {
            cur.get_or_insert_with(|| (i * w, Vec::new()))
                .1
                .extend_from_slice(c);
        } else if let Some(sg) = cur.take() {
            segs.push(sg);
        }
    }
    segs.extend(cur);
    // Run lengths of "on" stretches, in windows.
    let mut runs = Vec::new();
    let mut n = 0;
    for &o in &on {
        if o {
            n += 1;
        } else if n > 0 {
            runs.push(n);
            n = 0;
        }
    }
    let duty = on.iter().filter(|o| **o).count() as f32 / on.len().max(1) as f32;
    let typical = if runs.is_empty() {
        0.0
    } else {
        median(&runs.iter().map(|&r| r as f32).collect::<Vec<_>>()) * 2.5
    };
    // DMR: ~27.5 ms bursts in a 60 ms frame.
    let tdma = runs.len() >= 4 && (0.25..0.75).contains(&duty) && (18.0..40.0).contains(&typical);
    (segs, tdma)
}

/// Strongest cyclic line among `rates` in the indexed series `g` (normalised 0..1).
fn best_rate(g: &[(usize, f32)], rates: &[f32]) -> Option<(f32, f32)> {
    let mean = g.iter().map(|p| p.1).sum::<f32>() / g.len().max(1) as f32;
    let total = g.iter().map(|p| (p.1 - mean).abs()).sum::<f32>().max(1e-12);
    rates
        .iter()
        .map(|&r| {
            let (mut re, mut im) = (0f64, 0f64);
            let w = 2.0 * std::f64::consts::PI * r as f64 / RATE as f64;
            for &(n, v) in g {
                let a = w * n as f64;
                re += (v - mean) as f64 * a.cos();
                im -= (v - mean) as f64 * a.sin();
            }
            (r, ((re * re + im * im).sqrt() / total as f64) as f32)
        })
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
}

/// Phase (in samples, modulo one symbol) of the symbol transitions.
fn rate_phase(g: &[(usize, f32)], rate: f32) -> f32 {
    let w = 2.0 * std::f64::consts::PI * rate as f64 / RATE as f64;
    let (mut re, mut im) = (0f64, 0f64);
    for &(n, v) in g {
        re += v as f64 * (w * n as f64).cos();
        im += v as f64 * (w * n as f64).sin();
    }
    let sps = RATE / rate;
    ((im.atan2(re) / (2.0 * std::f64::consts::PI)) as f32 * sps).rem_euclid(sps)
}

/// Frequency in the middle of each symbol (indexed samples, gaps allowed).
fn sample_symbols(f: &[(usize, f32)], sps: f32, transition: f32) -> Vec<f32> {
    let mut out = Vec::new();
    let mid = (transition + sps / 2.0).rem_euclid(sps);
    let mut last = i64::MIN;
    for &(n, v) in f {
        let k = ((n as f32 - mid) / sps).round();
        let t = (k * sps + mid).round() as i64;
        if t == n as i64 && k as i64 != last {
            out.push(v);
            last = k as i64;
        }
    }
    out
}

fn ctcss(f: &[f32]) -> Option<f32> {
    // Low-pass the frequency signal (speech is above 300 Hz) and decimate to 1 kHz.
    let mut dec = FirDecimator::new(lowpass(255, 300.0 / RATE), 48);
    let mut low = Vec::new();
    dec.process(f, &mut low);
    let low = &low[6.min(low.len())..];
    if low.len() < 300 {
        return None;
    }
    let power = low.iter().map(|v| v * v).sum::<f32>().max(1e-12);
    let g = |hz: f32| {
        let w = 2.0 * PI * hz / 1000.0;
        let (mut re, mut im) = (0f32, 0f32);
        for (n, v) in low.iter().enumerate() {
            re += v * (w * n as f32).cos();
            im += v * (w * n as f32).sin();
        }
        2.0 * (re * re + im * im) / low.len() as f32
    };
    let (best, p) = CTCSS
        .iter()
        .map(|&t| (t, g(t)))
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap())?;
    (p / power > 0.5).then_some(best)
}

/// Power of one tone in `f` (Goertzel, normalised like a sum of squares).
fn goertzel(f: &[f32], hz: f32) -> f32 {
    let w = 2.0 * PI * hz / RATE;
    let (mut re, mut im) = (0f32, 0f32);
    for (n, v) in f.iter().enumerate() {
        re += v * (w * n as f32).cos();
        im += v * (w * n as f32).sin();
    }
    2.0 * (re * re + im * im) / f.len().max(1) as f32
}

/// Frequency shift by `hz` (complex mixer).
fn shift(iq: &[Complex32], hz: f32, rate: f32) -> Vec<Complex32> {
    if hz.abs() < 1.0 {
        return iq.to_vec();
    }
    let w = 2.0 * std::f64::consts::PI * hz as f64 / rate as f64;
    iq.iter()
        .enumerate()
        .map(|(n, s)| {
            let a = w * n as f64;
            s * Complex32::new(a.cos() as f32, a.sin() as f32)
        })
        .collect()
}

fn median(v: &[f32]) -> f32 {
    percentile(v, 0.5)
}

fn percentile(v: &[f32], q: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    s[((s.len() - 1) as f32 * q) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    const IF: f32 = 240_000.0;

    struct Rng(u32);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (self.0 >> 8) as f32 / (1u32 << 24) as f32
        }
        fn gauss(&mut self) -> f32 {
            (-2.0 * self.next().max(1e-9).ln()).sqrt() * (2.0 * PI * self.next()).cos()
        }
    }

    /// Frequency-modulated IQ from a per-sample frequency track (Hz), plus noise.
    fn fm(freq: &[f32], gate: impl Fn(usize) -> bool, noise: f32, rng: &mut Rng) -> Vec<Complex32> {
        let mut ph = 0f32;
        freq.iter()
            .enumerate()
            .map(|(n, &fr)| {
                ph += 2.0 * PI * fr / IF;
                let s = if gate(n) {
                    Complex32::from_polar(1.0, ph)
                } else {
                    Complex32::new(0.0, 0.0)
                };
                s + Complex32::new(rng.gauss(), rng.gauss()) * noise
            })
            .collect()
    }

    /// Random FSK symbols, smoothed like a real transmit filter.
    fn fsk(levels: &[f32], rate: f32, secs: f32, rng: &mut Rng) -> Vec<f32> {
        let sps = IF / rate;
        let n = (IF * secs) as usize;
        let raw: Vec<f32> = (0..n)
            .scan((0.0f32, 0.0f32), |(t, cur), _| {
                *t += 1.0;
                if *t >= sps {
                    *t -= sps;
                    *cur = levels[(rng.next() * levels.len() as f32) as usize % levels.len()];
                }
                Some(*cur)
            })
            .collect();
        let k = (sps * 0.5) as usize;
        let mut out = vec![0f32; n];
        let mut acc = 0f32;
        for i in 0..n {
            acc += raw[i];
            if i >= k {
                acc -= raw[i - k];
            }
            out[i] = acc / k as f32;
        }
        out
    }

    fn run(iq: &[Complex32]) -> Ident {
        analyze(iq, IF)
    }

    #[test]
    fn dmr_tdma() {
        let mut r = Rng(1);
        let f = fsk(&[-1944.0, -648.0, 648.0, 1944.0], 4800.0, 0.6, &mut r);
        // 27.5 ms bursts every 60 ms.
        let slot = |n: usize| (n as f32 / IF * 1000.0) % 60.0 < 27.5;
        let id = run(&fm(&f, slot, 0.05, &mut r));
        assert_eq!(id.label, "DMR", "{id:?}");
        assert_eq!(id.levels, Some(4));
        assert!(id.tdma);
    }

    #[test]
    fn continuous_4fsk_4800_and_2400() {
        let mut r = Rng(2);
        let f = fsk(&[-1800.0, -600.0, 600.0, 1800.0], 4800.0, 0.6, &mut r);
        let id = run(&fm(&f, |_| true, 0.05, &mut r));
        assert_eq!(id.label, "DMR veya P25 Faz 1", "{id:?}");
        let f = fsk(&[-1050.0, -350.0, 350.0, 1050.0], 2400.0, 0.6, &mut r);
        let id = run(&fm(&f, |_| true, 0.05, &mut r));
        assert_eq!(id.label, "NXDN48 veya dPMR", "{id:?}");
    }

    #[test]
    fn pager_2fsk() {
        let mut r = Rng(3);
        let f = fsk(&[-4500.0, 4500.0], 1200.0, 0.6, &mut r);
        let id = run(&fm(&f, |_| true, 0.05, &mut r));
        assert_eq!(id.label, "Ã‡aÄŸrÄ± cihazÄ± (POCSAG/FLEX)", "{id:?}");
        assert_eq!(id.levels, Some(2));
    }

    #[test]
    fn analog_fm_with_ctcss() {
        let mut r = Rng(4);
        let n = (IF * 0.8) as usize;
        let f: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / IF;
                // "Speech": a few drifting tones, plus 88.5 Hz CTCSS at 500 Hz deviation.
                1200.0 * (2.0 * PI * 430.0 * t + 3.0 * (2.0 * PI * 3.0 * t).sin()).sin()
                    + 900.0 * (2.0 * PI * 1130.0 * t + 5.0 * (2.0 * PI * 2.0 * t).sin()).sin()
                    + 500.0 * (2.0 * PI * 88.5 * t).sin()
            })
            .collect();
        let id = run(&fm(&f, |_| true, 0.05, &mut r));
        assert_eq!(id.label, "Analog FM", "{id:?}");
        assert_eq!(id.ctcss_hz, Some(88.5));
    }

    #[test]
    fn carrier_and_noise() {
        let mut r = Rng(5);
        let f = vec![0.0f32; (IF * 0.5) as usize];
        let id = run(&fm(&f, |_| true, 0.05, &mut r));
        assert_eq!(id.family, "carrier", "{id:?}");
        let id = run(&fm(&f, |_| false, 0.05, &mut r));
        assert_eq!(id.family, "none", "{id:?}");
    }

    #[test]
    fn tetra_pi4_dqpsk() {
        let mut r = Rng(6);
        let rate = 18_000.0;
        let sps = IF / rate;
        let n = (IF * 0.5) as usize;
        let nsym = (n as f32 / sps) as usize + 2;
        let mut ph = 0f32;
        let syms: Vec<Complex32> = (0..nsym)
            .map(|_| {
                ph += [PI / 4.0, 3.0 * PI / 4.0, -PI / 4.0, -3.0 * PI / 4.0]
                    [(r.next() * 4.0) as usize % 4];
                Complex32::from_polar(1.0, ph)
            })
            .collect();
        // Raised-cosine-ish pulse: interpolate symbols with a Hann-shaped kernel.
        let iq: Vec<Complex32> = (0..n)
            .map(|i| {
                let t = i as f32 / sps;
                let k = t.floor() as usize;
                let mut acc = Complex32::new(0.0, 0.0);
                for j in k.saturating_sub(2)..(k + 3).min(nsym) {
                    let d = (t - j as f32).abs();
                    let w = if d < 1.0 {
                        0.5 + 0.5 * (PI * d).cos()
                    } else {
                        0.0
                    };
                    acc += syms[j] * w;
                }
                acc + Complex32::new(r.gauss(), r.gauss()) * 0.03
            })
            .collect();
        let id = run(&iq);
        assert_eq!(id.label, "TETRA", "{id:?}");
        assert_eq!(id.family, "psk");
    }
}
