//! APRS information field parsing (the common packet types).

use super::ax25::Frame;
use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AprsPacket {
    /// Unix ms (set by the receiver).
    pub time_ms: i64,
    /// Frequency it was heard on.
    pub freq_hz: u32,
    pub source: String,
    pub dest: String,
    pub path: String,
    /// "position", "message", "status", "object", "weather", "telemetry", "other".
    pub kind: String,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Symbol table + code, e.g. "/>" (car).
    pub symbol: String,
    /// Object/item name, or message addressee.
    pub name: String,
    /// Comment, message text or status.
    pub text: String,
    /// The information field as received.
    pub raw: String,
}

pub fn parse(f: &Frame) -> AprsPacket {
    let info = String::from_utf8_lossy(&f.info).to_string();
    let mut p = AprsPacket {
        time_ms: 0,
        freq_hz: 0,
        source: f.source.clone(),
        dest: f.dest.clone(),
        path: f.path.join(","),
        kind: "other".into(),
        lat: None,
        lon: None,
        symbol: String::new(),
        name: String::new(),
        text: String::new(),
        raw: info.clone(),
    };
    let b = f.info.as_slice();
    let Some(&t) = b.first() else { return p };
    let rest = &info[info.char_indices().nth(1).map_or(info.len(), |(i, _)| i)..];
    match t {
        b'!' | b'=' => position(&mut p, rest),
        b'/' | b'@' => position(&mut p, rest.get(7..).unwrap_or("")),
        b'`' | b'\'' | 0x1c | 0x1d => mic_e(&mut p, &f.dest, b),
        b':' => {
            p.kind = "message".into();
            if let Some((to, text)) = rest.split_once(':') {
                p.name = to.trim().to_string();
                p.text = text.split('{').next().unwrap_or(text).to_string();
            }
        }
        b'>' => {
            p.kind = "status".into();
            p.text = rest.to_string();
        }
        b';' if rest.len() >= 17 => {
            // ;NAME_____*DDHHMMz<position>
            p.name = rest[..9].trim().to_string();
            position(&mut p, &rest[17..]);
            p.kind = "object".into();
        }
        b')' => {
            let end = rest.find(['!', '_']).unwrap_or(rest.len());
            p.name = rest[..end].to_string();
            position(&mut p, rest.get(end + 1..).unwrap_or(""));
            p.kind = "object".into();
        }
        b'_' => {
            p.kind = "weather".into();
            p.text = rest.to_string();
        }
        b'T' => {
            p.kind = "telemetry".into();
            p.text = rest.to_string();
        }
        _ => p.text = info.clone(),
    }
    p
}

/// Uncompressed "DDMM.mmN/DDDMM.mmE>" or compressed (base-91) position, then comment.
fn position(p: &mut AprsPacket, s: &str) {
    let b = s.as_bytes();
    if b.len() >= 19 && b[0].is_ascii_digit() {
        let lat = dm(&s[0..7], 2).map(|v| if b[7] == b'S' { -v } else { v });
        let lon = dm(&s[9..17], 3).map(|v| if b[17] == b'W' { -v } else { v });
        if let (Some(lat), Some(lon)) = (lat, lon) {
            p.kind = "position".into();
            p.lat = Some(lat);
            p.lon = Some(lon);
            p.symbol = format!("{}{}", b[8] as char, b[18] as char);
            p.text = s[19..].trim().to_string();
            weather_hint(p);
            return;
        }
    }
    if b.len() >= 13 && !b[0].is_ascii_digit() {
        let v91 = |x: &[u8]| {
            x.iter().try_fold(0u32, |a, &c| {
                (33..=124).contains(&c).then(|| a * 91 + (c - 33) as u32)
            })
        };
        if let (Some(la), Some(lo)) = (v91(&b[1..5]), v91(&b[5..9])) {
            p.kind = "position".into();
            p.lat = Some(90.0 - la as f64 / 380_926.0);
            p.lon = Some(-180.0 + lo as f64 / 190_463.0);
            p.symbol = format!("{}{}", b[0] as char, b[9] as char);
            p.text = s.get(13..).unwrap_or("").trim().to_string();
            weather_hint(p);
            return;
        }
    }
    p.text = s.to_string();
}

/// Weather stations send positions with symbol "_".
fn weather_hint(p: &mut AprsPacket) {
    if p.symbol.ends_with('_') {
        p.kind = "weather".into();
    }
}

/// "4100.00" (deg_digits = 2) -> 41.0
fn dm(s: &str, deg_digits: usize) -> Option<f64> {
    let s = s.replace(' ', "0");
    let d: f64 = s.get(..deg_digits)?.parse().ok()?;
    let m: f64 = s.get(deg_digits..)?.parse().ok()?;
    (m < 60.0).then_some(d + m / 60.0)
}

/// Mic-E (Kenwood/Yaesu): latitude hidden in the destination call.
fn mic_e(p: &mut AprsPacket, dest: &str, b: &[u8]) {
    let d: Vec<u8> = dest.split('-').next().unwrap_or("").bytes().collect();
    if d.len() < 6 || b.len() < 9 {
        p.text = p.raw.clone();
        return;
    }
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'A'..=b'J' => Some(c - b'A'),
        b'P'..=b'Y' => Some(c - b'P'),
        b'K' | b'L' | b'Z' => Some(0),
        _ => None,
    };
    let Some(ds) = d[..6]
        .iter()
        .map(|&c| digit(c))
        .collect::<Option<Vec<u8>>>()
    else {
        p.text = p.raw.clone();
        return;
    };
    let north = d[3] >= b'P';
    let lon_off = d[4] >= b'P';
    let west = d[5] >= b'P';
    let lat = ds[0] as f64 * 10.0
        + ds[1] as f64
        + (ds[2] as f64 * 10.0 + ds[3] as f64 + (ds[4] as f64 * 10.0 + ds[5] as f64) / 100.0)
            / 60.0;
    let mut deg = b[1] as i32 - 28;
    if lon_off {
        deg += 100;
    }
    if (180..=189).contains(&deg) {
        deg -= 80;
    } else if (190..=199).contains(&deg) {
        deg -= 190;
    }
    let mut min = b[2] as i32 - 28;
    if min >= 60 {
        min -= 60;
    }
    let hun = b[3] as i32 - 28;
    let lon = deg as f64 + (min as f64 + hun as f64 / 100.0) / 60.0;
    p.kind = "position".into();
    p.lat = Some(if north { lat } else { -lat });
    p.lon = Some(if west { -lon } else { lon });
    p.symbol = format!("{}{}", b[8] as char, b[7] as char);
    p.text = String::from_utf8_lossy(&b[9..]).trim().to_string();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(dest: &str, info: &[u8]) -> Frame {
        Frame {
            dest: dest.into(),
            source: "TA1ABC-9".into(),
            path: vec!["WIDE1-1*".into()],
            info: info.to_vec(),
        }
    }

    #[test]
    fn uncompressed_position() {
        let p = parse(&frame("APRS", b"!4100.50N/02858.20E>Arac"));
        assert_eq!(p.kind, "position");
        assert!((p.lat.unwrap() - 41.008333).abs() < 1e-4);
        assert!((p.lon.unwrap() - 28.97).abs() < 1e-4);
        assert_eq!(p.symbol, "/>");
        assert_eq!(p.text, "Arac");
        assert_eq!(p.path, "WIDE1-1*");
    }

    #[test]
    fn timestamped_and_message_and_status() {
        let p = parse(&frame(
            "APRS",
            b"@092345z4903.50N/07201.75W_090/000g000t066",
        ));
        assert_eq!(p.kind, "weather");
        assert!((p.lon.unwrap() + 72.029166).abs() < 1e-4);
        let m = parse(&frame("APRS", b":TA2XYZ   :Merhaba{12"));
        assert_eq!(
            (m.kind.as_str(), m.name.as_str(), m.text.as_str()),
            ("message", "TA2XYZ", "Merhaba")
        );
        let s = parse(&frame("APRS", b">Ankara"));
        assert_eq!((s.kind.as_str(), s.text.as_str()), ("status", "Ankara"));
    }

    #[test]
    fn compressed_position() {
        // From the APRS spec: 49.5 N, 72.75 W.
        let p = parse(&frame("APRS", b"=/5L!!<*e7>7P["));
        assert_eq!(p.kind, "position");
        assert!((p.lat.unwrap() - 49.5).abs() < 1e-3, "{:?}", p.lat);
        assert!((p.lon.unwrap() + 72.75).abs() < 1e-3, "{:?}", p.lon);
    }

    #[test]
    fn mic_e_position() {
        // 33 25.64 N, 112 07.74 W ("V" = digit 6 + longitude offset 100).
        let p = parse(&frame("S32UVT", b"`(_fn\"Oj/"));
        assert_eq!(p.kind, "position");
        assert!((p.lat.unwrap() - 33.427333).abs() < 1e-4, "{:?}", p.lat);
        assert!((p.lon.unwrap() + 112.129).abs() < 1e-3, "{:?}", p.lon);
    }

    #[test]
    fn object() {
        let p = parse(&frame(
            "APRS",
            b";LEADER   *092345z4903.50N/07201.75W>088/036",
        ));
        assert_eq!((p.kind.as_str(), p.name.as_str()), ("object", "LEADER"));
        assert!(p.lat.is_some());
    }
}
