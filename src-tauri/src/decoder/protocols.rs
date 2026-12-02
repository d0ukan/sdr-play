//! Which digital protocols the user wants to hear, and the dsd-neo option that
//! decodes them fastest.

use serde::Deserialize;

/// Set of protocols, from the UI as names: "dmr", "p25", "nxdn", "dstar", "ysf",
/// "dpmr", "m17", "fm" and "am" (analog heard when no digital call is decoded).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(from = "Vec<String>")]
pub struct Protocols(pub u32);

impl Protocols {
    pub const DMR: u32 = 1;
    pub const P25: u32 = 2;
    pub const NXDN: u32 = 4;
    pub const DSTAR: u32 = 8;
    pub const YSF: u32 = 16;
    pub const DPMR: u32 = 32;
    pub const FM: u32 = 64;
    pub const AM: u32 = 128;
    pub const M17: u32 = 256;
    const DIGITAL: u32 = 63 | Self::M17;

    pub fn has_fm(self) -> bool {
        self.0 & Self::FM != 0
    }

    /// Only AM is wanted as the analog fallback (FM wins when both are on).
    pub fn am_only(self) -> bool {
        self.0 & Self::AM != 0 && !self.has_fm()
    }

    /// Analog (FM or AM) is heard too, so plain carriers and undecodable signals count.
    pub fn has_analog(self) -> bool {
        self.0 & (Self::FM | Self::AM) != 0
    }

    /// dsd-neo frame-type option. Single protocols get their own fast decoder,
    /// DMR+P25 share `-ft`; any wider mix needs `-fa`, which locks slower (2-5 s).
    pub fn dsd_flag(self) -> &'static str {
        match self.0 & Self::DIGITAL {
            Self::DMR => "-fs",
            0 | Self::P25 => "-ft",
            d if d & !(Self::DMR | Self::P25) == 0 => "-ft",
            Self::DSTAR => "-fd",
            Self::YSF => "-fy",
            Self::DPMR => "-fm",
            Self::M17 => "-fz",
            _ => "-fa",
        }
    }

    /// Whether a call with dsd-neo's protocol label may be heard.
    pub fn allows(self, label: &str) -> bool {
        Self::bit(label).map_or(self.0 & Self::DIGITAL == Self::DIGITAL, |b| self.0 & b != 0)
    }

    fn bit(label: &str) -> Option<u32> {
        let l = label.to_ascii_uppercase();
        Some(if l.starts_with("DMR") {
            Self::DMR
        } else if l.starts_with("P25") {
            Self::P25
        } else if l.starts_with("NXDN") {
            Self::NXDN
        } else if l.starts_with("DSTAR") || l.starts_with("D-STAR") {
            Self::DSTAR
        } else if l.starts_with("YSF") {
            Self::YSF
        } else if l.starts_with("DPMR") {
            Self::DPMR
        } else if l.starts_with("M17") {
            Self::M17
        } else {
            return None;
        })
    }
}

impl Default for Protocols {
    fn default() -> Self {
        Self(Self::DMR | Self::P25)
    }
}

impl From<Vec<String>> for Protocols {
    fn from(names: Vec<String>) -> Self {
        let bits = names
            .iter()
            .map(|n| match n.to_ascii_lowercase().as_str() {
                "dmr" => Self::DMR,
                "p25" => Self::P25,
                "nxdn" => Self::NXDN,
                "dstar" => Self::DSTAR,
                "ysf" => Self::YSF,
                "dpmr" => Self::DPMR,
                "m17" => Self::M17,
                "fm" => Self::FM,
                "am" => Self::AM,
                _ => 0,
            })
            .fold(0, |a, b| a | b);
        if bits == 0 {
            Self::default()
        } else {
            Self(bits)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(names: &[&str]) -> Protocols {
        names
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .into()
    }

    #[test]
    fn picks_fastest_decoder() {
        assert_eq!(p(&["dmr"]).dsd_flag(), "-fs");
        assert_eq!(p(&["p25"]).dsd_flag(), "-ft");
        assert_eq!(p(&["dmr", "p25", "fm"]).dsd_flag(), "-ft");
        assert_eq!(p(&["dstar"]).dsd_flag(), "-fd");
        assert_eq!(p(&["p25", "nxdn"]).dsd_flag(), "-fa");
        assert_eq!(p(&["fm"]).dsd_flag(), "-ft");
        assert_eq!(p(&["m17"]).dsd_flag(), "-fz");
        assert_eq!(p(&["m17", "fm"]).dsd_flag(), "-fz");
        assert_eq!(p(&["dmr", "m17"]).dsd_flag(), "-fa");
    }

    #[test]
    fn filters_by_label() {
        let only_p25 = p(&["p25"]);
        assert!(only_p25.allows("P25p1"));
        assert!(only_p25.allows("P25p2"));
        assert!(!only_p25.allows("DMR"));
        assert!(!only_p25.allows("M17"));
        assert!(p(&["m17"]).allows("M17"));
        assert!(!p(&["m17"]).allows("DMR"));
        let all = p(&["dmr", "p25", "nxdn", "dstar", "ysf", "dpmr", "m17"]);
        assert!(all.allows("X2-TDMA"));
    }
}
