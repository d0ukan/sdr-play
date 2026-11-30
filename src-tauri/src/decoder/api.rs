//! Client for dsd-neo's NDJSON telemetry API (`--api <port>`): subscribes to the
//! `call` topic and turns its per-slot state into [`CallInfo`] lists.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

/// One active or recently ended call on a slot, as shown in the UI.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CallInfo {
    /// 1-based slot (TDMA); 1 for FDMA protocols.
    pub slot: u8,
    pub active: bool,
    /// "DMR", "P25p1", "P25p2", "NXDN", "YSF", "DSTAR", "dPMR", ...
    pub protocol: String,
    pub talkgroup: String,
    pub source: String,
    /// "CC", "NAC", "RAN", ... (what `access_value` is).
    pub access_kind: String,
    /// Color code (DMR, decimal), NAC (P25, "#hex / decimal") or RAN (NXDN).
    pub access_value: String,
    pub encrypted: bool,
    pub emergency: bool,
    pub elapsed_ms: u64,
}

/// Raw `call` slot as sent by dsd-neo (only the fields we use).
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawSlot {
    slot: u8,
    state: u8,
    protocol_label: String,
    tg_text: String,
    src_text: String,
    tg_id: u64,
    src_id: u64,
    receive_kind: i32,
    receive_value: u64,
    receive_known: bool,
    enc: bool,
    emergency: bool,
    elapsed_ms: u64,
}

#[derive(Deserialize)]
struct Message {
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    slots: Vec<RawSlot>,
}

fn convert(raw: RawSlot) -> CallInfo {
    let (access_kind, access_value) = match (raw.receive_kind, raw.receive_known) {
        (_, false) => (String::new(), String::new()),
        (1, true) => ("CC".to_string(), raw.receive_value.to_string()),
        (2, true) => ("RAN".to_string(), raw.receive_value.to_string()),
        // NAC: hex as programmed in radios, then decimal.
        (3, true) => (
            "NAC".to_string(),
            format!("#{:03X} / {}", raw.receive_value, raw.receive_value),
        ),
        _ => (String::new(), String::new()),
    };
    let pick = |text: String, id: u64| {
        if !text.is_empty() {
            text
        } else if id != 0 {
            id.to_string()
        } else {
            String::new()
        }
    };
    CallInfo {
        slot: raw.slot + 1,
        active: raw.state == 2,
        protocol: raw.protocol_label,
        talkgroup: pick(raw.tg_text, raw.tg_id),
        source: pick(raw.src_text, raw.src_id),
        access_kind,
        access_value,
        encrypted: raw.enc,
        emergency: raw.emergency,
        elapsed_ms: raw.elapsed_ms,
    }
}

/// Parses one API line. Returns `Some(calls)` for `call` messages.
pub fn parse_line(line: &str) -> Option<Vec<CallInfo>> {
    let msg: Message = serde_json::from_str(line).ok()?;
    if msg.kind.as_deref() != Some("call") {
        return None;
    }
    Some(msg.slots.into_iter().map(convert).collect())
}

/// Live decode quality, from dsd-neo's `quality` topic.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct QualityInfo {
    /// Share of voice frames that passed FEC, percent (all protocols).
    pub voice_ok_pct: Option<f32>,
    /// Bit error rate of voice frames, percent (P25, where dsd-neo counts bit errors).
    pub ber_pct: Option<f32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawFec {
    valid: bool,
    ok_pct: f32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawVoiceErr {
    valid: bool,
    errs_per_frame: f32,
}

#[derive(Deserialize)]
struct RawQuality {
    #[serde(default)]
    voice_fec: RawFec,
    #[serde(default)]
    p1_voice: RawVoiceErr,
    #[serde(default)]
    p2_voice: Vec<RawVoiceErr>,
}

/// IMBE (P25 Phase 1) voice frames carry 144 coded bits, AMBE+2 (Phase 2) 72.
const P1_FRAME_BITS: f32 = 144.0;
const P2_FRAME_BITS: f32 = 72.0;

/// Parses a `quality` message.
pub fn parse_quality(line: &str) -> Option<QualityInfo> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v.get("type")?.as_str()? != "quality" {
        return None;
    }
    let q: RawQuality = serde_json::from_value(v).ok()?;
    let voice_ok_pct = q.voice_fec.valid.then_some(q.voice_fec.ok_pct);
    let ber_pct = if q.p1_voice.valid {
        Some(q.p1_voice.errs_per_frame / P1_FRAME_BITS * 100.0)
    } else {
        q.p2_voice
            .iter()
            .filter(|s| s.valid)
            .map(|s| s.errs_per_frame / P2_FRAME_BITS * 100.0)
            .fold(None, |acc: Option<f32>, x| {
                Some(acc.map_or(x, |a| a.max(x)))
            })
    };
    Some(QualityInfo {
        voice_ok_pct,
        ber_pct,
    })
}

pub enum ApiEvent {
    Calls(Vec<CallInfo>),
    Quality(QualityInfo),
}

/// Connects (retrying while dsd-neo starts up), subscribes, and calls `on_event` for
/// every changed `call` or `quality` update until the connection closes.
pub fn run(port: u16, mut on_event: impl FnMut(ApiEvent)) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let stream = loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(s) => break s,
            Err(e) if Instant::now() > deadline => return Err(format!("dsd-neo API: {e}")),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    };
    let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
    writer
        .write_all(b"{\"id\":1,\"cmd\":\"subscribe\",\"topics\":[\"call\",\"quality\"]}\n")
        .map_err(|e| e.to_string())?;

    // The API republishes at up to 4 Hz; only forward changes.
    let mut last_calls: Option<Vec<CallInfo>> = None;
    let mut last_quality: Option<QualityInfo> = None;
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        if let Some(calls) = parse_line(&line) {
            if last_calls.as_ref() != Some(&calls) {
                on_event(ApiEvent::Calls(calls.clone()));
                last_calls = Some(calls);
            }
        } else if let Some(q) = parse_quality(&line) {
            if last_quality.as_ref() != Some(&q) {
                on_event(ApiEvent::Quality(q.clone()));
                last_quality = Some(q);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quality() {
        let invalid = r#"{"type":"quality","seq":5,"valid":false,"voice_fec":{"valid":false,"ok":0,"err":0,"ok_pct":0},"p1_voice":{"valid":false,"errs_per_frame":0,"samples":0},"p2_voice":[{"valid":false,"errs_per_frame":0,"samples":0}]}"#;
        assert_eq!(parse_quality(invalid), Some(QualityInfo::default()));
        let p25 = r#"{"type":"quality","voice_fec":{"valid":true,"ok":90,"err":10,"ok_pct":90.0},"p1_voice":{"valid":true,"errs_per_frame":2.88,"samples":40},"p2_voice":[]}"#;
        let q = parse_quality(p25).unwrap();
        assert_eq!(q.voice_ok_pct, Some(90.0));
        assert!((q.ber_pct.unwrap() - 2.0).abs() < 1e-4);
        assert!(parse_quality(r#"{"type":"call","slots":[]}"#).is_none());
    }

    #[test]
    fn parses_p25_call() {
        let line = r#"{"type":"call","seq":12,"slots":[{"slot":0,"state":2,"name":"Dispatch","tg_text":"101","src_text":"","src_id":7,"protocol_label":"P25p1","receive_kind":3,"receive_value":659,"receive_known":true,"tg_id":101,"elapsed_ms":1815,"enc":false,"emergency":false}]}"#;
        let calls = parse_line(line).unwrap();
        assert_eq!(
            calls,
            vec![CallInfo {
                slot: 1,
                active: true,
                protocol: "P25p1".into(),
                talkgroup: "101".into(),
                source: "7".into(),
                access_kind: "NAC".into(),
                access_value: "#293 / 659".into(),
                encrypted: false,
                emergency: false,
                elapsed_ms: 1815,
            }]
        );
    }

    #[test]
    fn parses_dmr_slot2_and_ignores_other_topics() {
        let line = r#"{"type":"call","seq":3,"slots":[{"slot":1,"state":3,"protocol_label":"DMR","tg_id":9,"src_id":2861234,"receive_kind":1,"receive_value":1,"receive_known":true,"enc":true}]}"#;
        let c = &parse_line(line).unwrap()[0];
        assert_eq!(
            (c.slot, c.active, c.talkgroup.as_str(), c.source.as_str()),
            (2, false, "9", "2861234")
        );
        assert_eq!(
            (c.access_kind.as_str(), c.access_value.as_str(), c.encrypted),
            ("CC", "1", true)
        );
        assert!(parse_line(r#"{"type":"status","seq":2}"#).is_none());
        assert!(parse_line(r#"{"type":"call","seq":1,"slots":[]}"#)
            .unwrap()
            .is_empty());
    }
}
