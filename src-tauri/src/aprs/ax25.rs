//! HDLC deframing and AX.25 UI frame helpers.

/// 0x7E, sent LSB first.
pub const FLAG_BITS: [bool; 8] = [false, true, true, true, true, true, true, false];
/// Shortest valid frame: two addresses + control + PID + FCS.
const MIN_FRAME: usize = 7 + 7 + 1 + 1 + 2;
const MAX_FRAME: usize = 400;

/// CRC-16/X.25 as used by AX.25.
pub fn fcs(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0x8408
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Bit-level HDLC receiver: flags, bit unstuffing, FCS check.
#[derive(Default)]
pub struct Hdlc {
    pattern: u8,
    bits: Vec<bool>,
    active: bool,
}

impl Hdlc {
    pub fn in_frame(&self) -> bool {
        self.active && self.bits.len() > 16
    }

    /// Pushes one decoded (post-NRZI) bit; returns a frame (without FCS) when one ends cleanly.
    pub fn push(&mut self, bit: bool) -> Option<Vec<u8>> {
        self.pattern = (self.pattern >> 1) | if bit { 0x80 } else { 0 };
        if self.pattern == 0x7E {
            // The flag's first seven bits were collected as data: drop them.
            let n = self.bits.len().saturating_sub(7);
            self.bits.truncate(n);
            let frame = if self.active { self.take_frame() } else { None };
            self.bits.clear();
            self.active = true;
            return frame;
        }
        if !self.active {
            return None;
        }
        if self.pattern == 0xFE {
            // Seven ones: abort.
            self.active = false;
            self.bits.clear();
            return None;
        }
        if self.pattern & 0xFC == 0x7C {
            return None; // stuffed zero after five ones
        }
        self.bits.push(bit);
        if self.bits.len() > MAX_FRAME * 8 {
            self.active = false;
            self.bits.clear();
        }
        None
    }

    fn take_frame(&self) -> Option<Vec<u8>> {
        if self.bits.len() % 8 != 0 || self.bits.len() < MIN_FRAME * 8 {
            return None;
        }
        let bytes: Vec<u8> = self
            .bits
            .chunks(8)
            .map(|c| {
                c.iter()
                    .enumerate()
                    .fold(0u8, |b, (i, &v)| b | ((v as u8) << i))
            })
            .collect();
        let (body, crc) = bytes.split_at(bytes.len() - 2);
        (fcs(body) == u16::from_le_bytes([crc[0], crc[1]])).then(|| body.to_vec())
    }
}

/// A decoded AX.25 UI frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub dest: String,
    pub source: String,
    /// Digipeaters; a trailing '*' marks one that already repeated the frame.
    pub path: Vec<String>,
    pub info: Vec<u8>,
}

fn call(a: &[u8]) -> (String, bool, bool) {
    let name: String = a[..6]
        .iter()
        .map(|&b| (b >> 1) as char)
        .collect::<String>()
        .trim_end()
        .to_string();
    let ssid = (a[6] >> 1) & 0x0F;
    let s = if ssid > 0 {
        format!("{name}-{ssid}")
    } else {
        name
    };
    (s, a[6] & 0x80 != 0, a[6] & 1 != 0)
}

/// Parses a UI frame (APRS uses only those).
pub fn decode(frame: &[u8]) -> Option<Frame> {
    let mut pos = 0;
    let mut addrs = Vec::new();
    loop {
        let a = frame.get(pos..pos + 7)?;
        let (c, repeated, last) = call(a);
        addrs.push((c, repeated));
        pos += 7;
        if last || addrs.len() == 10 {
            break;
        }
    }
    if addrs.len() < 2 {
        return None;
    }
    let control = *frame.get(pos)?;
    let pid = *frame.get(pos + 1)?;
    if control & 0xEF != 0x03 || pid != 0xF0 {
        return None;
    }
    let path = addrs[2..]
        .iter()
        .map(|(c, r)| if *r { format!("{c}*") } else { c.clone() })
        .collect();
    Some(Frame {
        dest: addrs[0].0.clone(),
        source: addrs[1].0.clone(),
        path,
        info: frame[pos + 2..].to_vec(),
    })
}

#[cfg(test)]
pub fn encode_ui(source: &str, dest: &str, path: &[&str], info: &[u8]) -> Vec<u8> {
    let enc = |c: &str, last: bool| {
        let (name, ssid) = c
            .split_once('-')
            .map(|(n, s)| (n, s.parse::<u8>().unwrap()))
            .unwrap_or((c, 0));
        let mut a: Vec<u8> = format!("{name:<6}").bytes().map(|b| b << 1).collect();
        a.push(0x60 | (ssid << 1) | last as u8);
        a
    };
    let mut f = enc(dest, false);
    f.extend(enc(source, path.is_empty()));
    for (i, p) in path.iter().enumerate() {
        f.extend(enc(p, i == path.len() - 1));
    }
    f.extend([0x03, 0xF0]);
    f.extend_from_slice(info);
    f
}

#[cfg(test)]
pub fn with_fcs(frame: &[u8]) -> Vec<u8> {
    let mut f = frame.to_vec();
    f.extend(fcs(frame).to_le_bytes());
    f
}

/// Bytes -> HDLC bits (LSB first) with a zero stuffed after five ones.
#[cfg(test)]
pub fn stuff(bytes: &[u8]) -> Vec<bool> {
    let mut out = Vec::new();
    let mut ones = 0;
    for &b in bytes {
        for i in 0..8 {
            let bit = (b >> i) & 1 == 1;
            out.push(bit);
            ones = if bit { ones + 1 } else { 0 };
            if ones == 5 {
                out.push(false);
                ones = 0;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdlc_round_trip() {
        let frame = encode_ui(
            "TA1ABC-9",
            "APRS",
            &["WIDE1-1", "WIDE2-1"],
            b">hello \x7e\xff",
        );
        let mut h = Hdlc::default();
        let mut got = Vec::new();
        let bits: Vec<bool> = FLAG_BITS
            .iter()
            .chain(FLAG_BITS.iter())
            .copied()
            .chain(stuff(&with_fcs(&frame)))
            .chain(FLAG_BITS)
            .collect();
        for b in bits {
            if let Some(f) = h.push(b) {
                got.push(f);
            }
        }
        assert_eq!(got, vec![frame.clone()]);
        let f = decode(&frame).unwrap();
        assert_eq!(f.source, "TA1ABC-9");
        assert_eq!(f.dest, "APRS");
        assert_eq!(f.path, vec!["WIDE1-1", "WIDE2-1"]);
        assert_eq!(f.info, b">hello \x7e\xff");
    }
}
