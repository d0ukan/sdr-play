//! Band scanner: hop planning and channel detection.
//!
//! The RTL-SDR sees `sample_rate` of spectrum at once, so instead of stepping
//! channel by channel the scanner hops the tuner across the band in wide steps and
//! reads every channel of each hop from one averaged FFT. A 70 MHz band takes ~37
//! hops; at ~70 ms per hop that is a full sweep in about 2.5 s.

use serde::Deserialize;

/// Fraction of the sample rate on each side of the hop center that is trusted
/// (the edges are attenuated by the anti-alias filter).
const USABLE_HALF: f64 = 0.40;
/// Bins this close to the hop center (Hz) are ignored: the DC spike.
const DC_GUARD_HZ: f64 = 3_000.0;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanConfig {
    pub start_hz: u32,
    pub end_hz: u32,
    /// Channel raster, e.g. 12_500.
    pub raster_hz: u32,
    /// Detection threshold above the hop's noise floor, dB.
    pub threshold_db: f32,
    /// How long a held channel may stay quiet before scanning resumes, ms.
    pub hang_ms: u32,
    /// Digital mode: ignore narrow unmodulated carriers (spurs, beacons).
    #[serde(default = "yes")]
    pub skip_carriers: bool,
    /// Digital mode: what to do with a held channel that never decodes.
    #[serde(default)]
    pub undecoded: Undecoded,
    /// Memory scan: only these frequencies (start/end/raster then only set the
    /// noise-floor grid). Empty = scan the whole band.
    #[serde(default)]
    pub channels: Vec<u32>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Undecoded {
    /// Skip it for a few minutes, then try again.
    #[default]
    Skip,
    /// Skip it until scanning is restarted.
    Session,
    /// Add it to the persistent lockouts.
    Lock,
}

/// Width of the part of a channel within 10 dB of its strongest bin, Hz. A plain
/// carrier is ~1 kHz; DMR/P25/NXDN fill several kHz.
pub fn occupied_width(
    bins_db: &[f32],
    center_hz: u32,
    sample_rate: u32,
    freq_hz: u32,
    channel_bw_hz: f64,
) -> f64 {
    let n = bins_db.len();
    if n == 0 {
        return 0.0;
    }
    let bin_hz = sample_rate as f64 / n as f64;
    let low = center_hz as f64 - sample_rate as f64 / 2.0;
    let a = (((freq_hz as f64 - channel_bw_hz / 2.0) - low) / bin_hz)
        .ceil()
        .max(0.0) as usize;
    let b = ((((freq_hz as f64 + channel_bw_hz / 2.0) - low) / bin_hz).floor() as usize).min(n - 1);
    let in_ch: Vec<f32> = (a..=b)
        .filter(|&i| (low + i as f64 * bin_hz - center_hz as f64).abs() >= DC_GUARD_HZ)
        .map(|i| bins_db[i])
        .collect();
    let Some(peak) = in_ch.iter().cloned().reduce(f32::max) else {
        return 0.0;
    };
    in_ch.iter().filter(|&&v| v >= peak - 10.0).count() as f64 * bin_hz
}

/// Hop center frequencies covering `[start, end]`. Centers sit half a raster off the
/// channel grid so the DC spike always falls between two channels.
pub fn hop_centers(cfg: &ScanConfig, sample_rate: u32) -> Vec<u32> {
    if !cfg.channels.is_empty() {
        return channel_hops(&cfg.channels, sample_rate);
    }
    let span = 2.0 * USABLE_HALF * sample_rate as f64;
    let raster = cfg.raster_hz.max(1) as f64;
    // Hop spacing is a whole number of channels so the grid offset stays constant.
    let step = (span / raster).floor().max(1.0) * raster;
    let start = cfg.start_hz as f64;
    let end = (cfg.end_hz as f64).max(start);
    let mut centers = Vec::new();
    // First center: a whole number of channels above the start, plus half a channel.
    let mut c = start + ((step / 2.0) / raster).floor() * raster + raster / 2.0;
    loop {
        centers.push(c.round() as u32);
        if c + step / 2.0 >= end {
            break;
        }
        c += step;
    }
    centers
}

/// Hops covering a list of channels: as many channels per hop as fit in the usable
/// span, none of them on the DC spike.
fn channel_hops(channels: &[u32], sample_rate: u32) -> Vec<u32> {
    let half = USABLE_HALF * sample_rate as f64;
    let mut sorted: Vec<u32> = channels.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut hops = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let first = sorted[i] as f64;
        // Place the hop so the first channel sits near its lower usable edge.
        let mut c = first + half - 20_000.0;
        let covered = |c: f64| {
            sorted[i..]
                .iter()
                .take_while(|&&f| (f as f64) <= c + half)
                .count()
        };
        // Nudge the center off any channel it would put on DC.
        for _ in 0..40 {
            let n = covered(c);
            if !sorted[i..i + n]
                .iter()
                .any(|&f| (f as f64 - c).abs() < DC_GUARD_HZ * 2.0)
            {
                break;
            }
            c -= 5_000.0;
        }
        hops.push(c.round() as u32);
        i += covered(c).max(1);
    }
    hops
}

/// One active channel found in a hop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub freq_hz: u32,
    /// Level above the hop's noise floor, dB.
    pub above_floor_db: f32,
}

/// Finds channels above the threshold in one averaged, DC-centred spectrum
/// (`bins_db[0]` = lowest frequency). Returns (noise floor dBFS, hits).
pub fn detect(
    bins_db: &[f32],
    center_hz: u32,
    sample_rate: u32,
    cfg: &ScanConfig,
    channel_bw_hz: f64,
    is_locked_out: impl Fn(u32) -> bool,
) -> (f32, Vec<Hit>) {
    let (floor, levels) = channel_levels(bins_db, center_hz, sample_rate, cfg, channel_bw_hz);
    if levels.is_empty() {
        return (f32::NAN, Vec::new());
    }
    let raster = cfg.raster_hz.max(1) as f64;
    let mut hits: Vec<Hit> = levels
        .iter()
        .filter(|(f, l)| *l - floor >= cfg.threshold_db && !is_locked_out(*f))
        .map(|&(f, l)| Hit {
            freq_hz: f,
            above_floor_db: l - floor,
        })
        .collect();
    // A strong signal also lifts its neighbours: keep only local maxima.
    hits.retain(|h| {
        !levels.iter().any(|&(f, l)| {
            (f as i64 - h.freq_hz as i64).unsigned_abs() as f64 <= raster * 1.01
                && f != h.freq_hz
                && l - floor > h.above_floor_db
        })
    });
    hits.sort_by(|a, b| b.above_floor_db.partial_cmp(&a.above_floor_db).unwrap());
    (floor, hits)
}

/// Level of one channel above the hop's noise floor, dB (`None` if outside the hop).
pub fn level_above_floor(
    bins_db: &[f32],
    center_hz: u32,
    sample_rate: u32,
    cfg: &ScanConfig,
    channel_bw_hz: f64,
    freq_hz: u32,
) -> Option<f32> {
    let (floor, levels) = channel_levels(bins_db, center_hz, sample_rate, cfg, channel_bw_hz);
    let raster = cfg.raster_hz.max(1) as i64;
    levels
        .iter()
        .filter(|(f, _)| (*f as i64 - freq_hz as i64).abs() * 2 < raster)
        .map(|(_, l)| l - floor)
        .next()
}

/// Power of every raster channel inside the band and the hop's usable span, plus the
/// noise floor (median channel power). Levels are dBFS.
fn channel_levels(
    bins_db: &[f32],
    center_hz: u32,
    sample_rate: u32,
    cfg: &ScanConfig,
    channel_bw_hz: f64,
) -> (f32, Vec<(u32, f32)>) {
    let n = bins_db.len();
    if n == 0 {
        return (f32::NAN, Vec::new());
    }
    let bin_hz = sample_rate as f64 / n as f64;
    let lo_edge = center_hz as f64 - USABLE_HALF * sample_rate as f64;
    let hi_edge = center_hz as f64 + USABLE_HALF * sample_rate as f64;
    let raster = cfg.raster_hz.max(1) as f64;
    let base = ((lo_edge - (center_hz as f64 - sample_rate as f64 / 2.0)) / bin_hz) as isize;
    // Mean linear power of the bins within the channel at `f`, skipping DC.
    let level = |f: f64| -> Option<f32> {
        let (mut sum, mut cnt) = (0f64, 0usize);
        let a = ((f - channel_bw_hz / 2.0 - lo_edge) / bin_hz) as isize;
        let b = ((f + channel_bw_hz / 2.0 - lo_edge) / bin_hz) as isize;
        for i in a..=b {
            let idx = base + i;
            if idx < 0 || idx as usize >= n {
                continue;
            }
            let bin_f = center_hz as f64 - sample_rate as f64 / 2.0 + idx as f64 * bin_hz;
            if (bin_f - center_hz as f64).abs() < DC_GUARD_HZ {
                continue;
            }
            sum += 10f64.powf(bins_db[idx as usize] as f64 / 10.0);
            cnt += 1;
        }
        (cnt > 0).then(|| (10.0 * (sum / cnt as f64).log10()) as f32)
    };

    if !cfg.channels.is_empty() {
        // Memory scan: the floor comes from a grid over the whole hop, the levels
        // only from the listed channels inside it.
        let mut grid = Vec::new();
        let mut f = lo_edge;
        while f <= hi_edge {
            if let Some(l) = level(f) {
                grid.push(l);
            }
            f += raster;
        }
        if grid.is_empty() {
            return (f32::NAN, Vec::new());
        }
        grid.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let floor = grid[grid.len() / 2];
        let levels = cfg
            .channels
            .iter()
            .filter(|&&f| f as f64 >= lo_edge && f as f64 <= hi_edge)
            .filter_map(|&f| level(f as f64).map(|l| (f, l)))
            .collect();
        return (floor, levels);
    }

    // Channel grid inside both the band and this hop's usable span.
    let first = ((lo_edge.max(cfg.start_hz as f64) - cfg.start_hz as f64) / raster).ceil();
    let mut levels: Vec<(u32, f32)> = Vec::new();
    let mut k = first;
    loop {
        let f = cfg.start_hz as f64 + k * raster;
        if f > hi_edge || f > cfg.end_hz as f64 {
            break;
        }
        if let Some(l) = level(f) {
            levels.push((f.round() as u32, l));
        }
        k += 1.0;
    }
    if levels.is_empty() {
        return (f32::NAN, Vec::new());
    }
    let mut sorted: Vec<f32> = levels.iter().map(|l| l.1).collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let floor = sorted[sorted.len() / 2];
    (floor, levels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ScanConfig {
        ScanConfig {
            start_hz: 430_000_000,
            end_hz: 440_000_000,
            raster_hz: 12_500,
            threshold_db: 10.0,
            hang_ms: 2000,
            skip_carriers: true,
            undecoded: Undecoded::Skip,
            channels: Vec::new(),
        }
    }

    #[test]
    fn memory_scan_hops_and_detects_only_listed_channels() {
        let mut c = cfg();
        c.channels = vec![433_500_000, 433_600_000, 446_006_250, 159_881_250];
        let rate = 2_400_000;
        let hops = hop_centers(&c, rate);
        let half = USABLE_HALF * rate as f64;
        assert_eq!(hops.len(), 3, "{hops:?}");
        for &f in &c.channels {
            assert!(
                hops.iter().any(|&h| {
                    let d = (f as f64 - h as f64).abs();
                    d <= half && d >= DC_GUARD_HZ
                }),
                "{f} not covered by {hops:?}"
            );
        }
        // Signals at a listed and an unlisted channel; only the listed one is a hit.
        let center = hops
            .iter()
            .copied()
            .find(|&h| (h as f64 - 433_500_000.0).abs() < half)
            .unwrap();
        let n = 8192;
        let bin_hz = rate as f64 / n as f64;
        let mut bins = vec![-80.0f32; n];
        for (i, b) in bins.iter_mut().enumerate() {
            let f = center as f64 - rate as f64 / 2.0 + i as f64 * bin_hz;
            if (f - 433_500_000.0).abs() < 4_000.0 || (f - 433_800_000.0).abs() < 4_000.0 {
                *b = -40.0;
            }
        }
        let (floor, hits) = detect(&bins, center, rate, &c, 8_000.0, |_| false);
        assert!((floor + 80.0).abs() < 0.5, "floor {floor}");
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].freq_hz, 433_500_000);
    }

    #[test]
    fn hops_cover_band_without_channels_on_dc() {
        let c = cfg();
        let hops = hop_centers(&c, 2_400_000);
        assert_eq!(hops.len(), 6, "{hops:?}");
        // Every channel lies inside some hop's usable span and off its DC.
        let half = (USABLE_HALF * 2_400_000.0) as i64;
        let mut f = c.start_hz;
        while f <= c.end_hz {
            assert!(
                hops.iter().any(|&h| {
                    let d = f as i64 - h as i64;
                    d.abs() <= half && d.abs() as f64 >= DC_GUARD_HZ
                }),
                "channel {f} not covered"
            );
            f += c.raster_hz;
        }
    }

    #[test]
    fn detects_carrier_and_ignores_neighbours() {
        let c = cfg();
        let rate = 2_400_000;
        let center = 433_306_250;
        let n = 8192;
        let bin_hz = rate as f64 / n as f64;
        let mut bins = vec![-80.0f32; n];
        // Signal at 433.500 MHz, ~8 kHz wide, 40 dB over the floor.
        for (i, b) in bins.iter_mut().enumerate() {
            let f = center as f64 - rate as f64 / 2.0 + i as f64 * bin_hz;
            if (f - 433_500_000.0).abs() < 4_000.0 {
                *b = -40.0;
            }
        }
        let (floor, hits) = detect(&bins, center, rate, &c, 8_000.0, |_| false);
        assert!((floor + 80.0).abs() < 0.5, "floor {floor}");
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].freq_hz, 433_500_000);
        assert!(hits[0].above_floor_db > 35.0);

        let (_, hits) = detect(&bins, center, rate, &c, 8_000.0, |f| f == 433_500_000);
        assert!(hits.is_empty(), "locked out: {hits:?}");
    }

    #[test]
    fn width_tells_carrier_from_digital() {
        let rate = 2_400_000;
        let center = 433_306_250;
        let n = 8192;
        let bin_hz = rate as f64 / n as f64;
        let idx = |f: f64| ((f - (center as f64 - rate as f64 / 2.0)) / bin_hz).round() as usize;
        let mut bins = vec![-80.0f32; n];
        // 7 kHz wide digital signal at 433.500, single-bin carrier at 433.400.
        for i in idx(433_496_500.0)..=idx(433_503_500.0) {
            bins[i] = -45.0;
        }
        let c = idx(433_400_000.0);
        bins[c] = -40.0;
        bins[c - 1] = -46.0;
        bins[c + 1] = -46.0;
        let wide = occupied_width(&bins, center, rate, 433_500_000, 8_000.0);
        let narrow = occupied_width(&bins, center, rate, 433_400_000, 8_000.0);
        assert!(wide > 5_000.0, "{wide}");
        assert!(narrow < 1_500.0, "{narrow}");
    }
}
