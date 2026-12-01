//! Persistent call log (SQLite). One row per call: who talked on which
//! frequency and protocol, for how long, and how clean the decode was.

use crate::aprs::AprsPacket;
use crate::decoder::{CallInfo, QualityInfo};
use rusqlite::{params, params_from_iter, Connection};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Log directory: `SDR_PLAY_LOG_DIR`, else `logs/` next to the project (kept off C:).
pub fn log_dir() -> PathBuf {
    std::env::var("SDR_PLAY_LOG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("logs")
        })
}

/// One logged call, as sent to the UI.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CallRow {
    pub id: i64,
    /// Unix time, ms.
    pub start_ms: i64,
    pub duration_ms: i64,
    pub freq_hz: u32,
    pub protocol: String,
    pub talkgroup: String,
    pub source: String,
    /// "CC 1", "NAC 293", ...
    pub access: String,
    pub slot: u8,
    pub encrypted: bool,
    pub emergency: bool,
    /// Average voice BER over the call, percent (when measured).
    pub ber_pct: Option<f64>,
    /// Call still on air.
    pub active: bool,
    /// Transmissions merged into this row (see [`Filter::group`]).
    pub count: u32,
    /// Start of the newest merged transmission, unix ms.
    pub last_ms: i64,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Filter {
    /// Unix ms; 0 = no bound.
    pub from_ms: i64,
    pub to_ms: i64,
    /// "DMR", "P25", ... ("" = all). Matched as a prefix.
    pub protocol: String,
    /// Free text matched against talkgroup, source and frequency (MHz).
    pub text: String,
    pub limit: u32,
    /// Merge back-to-back transmissions of the same talker, frequency and access code.
    pub group: bool,
}

/// Transmissions further apart than this are not merged.
const GROUP_GAP_MS: i64 = 15 * 60 * 1000;

struct OpenCall {
    id: i64,
    start: i64,
    talkgroup: String,
    source: String,
    ber_sum: f64,
    ber_n: u32,
    encrypted: bool,
}

pub struct CallLog {
    conn: Mutex<Connection>,
    /// Calls on air, by (slot, protocol).
    open: Mutex<HashMap<(u8, String), OpenCall>>,
}

impl CallLog {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("cannot open call log: {e}"))?;
        Self::init(conn)
    }

    #[cfg(test)]
    fn in_memory() -> Self {
        Self::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn init(conn: Connection) -> Result<Self, String> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS calls (
                 id INTEGER PRIMARY KEY,
                 start_ms INTEGER NOT NULL,
                 end_ms INTEGER,
                 freq_hz INTEGER NOT NULL,
                 protocol TEXT NOT NULL,
                 talkgroup TEXT NOT NULL,
                 source TEXT NOT NULL,
                 access TEXT NOT NULL,
                 slot INTEGER NOT NULL,
                 encrypted INTEGER NOT NULL,
                 emergency INTEGER NOT NULL,
                 ber_pct REAL
             );
             CREATE INDEX IF NOT EXISTS calls_start ON calls(start_ms);
             CREATE TABLE IF NOT EXISTS aprs (
                 id INTEGER PRIMARY KEY,
                 time_ms INTEGER NOT NULL,
                 freq_hz INTEGER NOT NULL,
                 source TEXT NOT NULL,
                 dest TEXT NOT NULL,
                 path TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 lat REAL,
                 lon REAL,
                 symbol TEXT NOT NULL,
                 name TEXT NOT NULL,
                 text TEXT NOT NULL,
                 raw TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS aprs_time ON aprs(time_ms);
             -- Calls left open by a crash or a power cut are closed at their start.
             UPDATE calls SET end_ms = start_ms WHERE end_ms IS NULL;",
        )
        .map_err(|e| format!("call log setup failed: {e}"))?;
        // Older rows stored the NAC as bare hex ("NAC 126"): rewrite as "NAC #126 / 294".
        let old: Vec<(i64, String)> = conn
            .prepare("SELECT id, access FROM calls WHERE access LIKE 'NAC %' AND access NOT LIKE 'NAC #%'")
            .and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .unwrap_or_default();
        for (id, access) in old {
            if let Ok(v) = u64::from_str_radix(access.trim_start_matches("NAC ").trim(), 16) {
                let _ = conn.execute(
                    "UPDATE calls SET access = ?1 WHERE id = ?2",
                    params![format!("NAC #{v:03X} / {v}"), id],
                );
            }
        }
        Ok(Self {
            conn: Mutex::new(conn),
            open: Mutex::new(HashMap::new()),
        })
    }

    /// Feeds the decoder's current call list; opens and closes rows as calls start and end.
    pub fn on_calls(&self, calls: &[CallInfo], freq_hz: u32) {
        let now = now_ms();
        let conn = self.conn.lock().unwrap();
        let mut open = self.open.lock().unwrap();
        let mut seen = Vec::new();
        for c in calls
            .iter()
            .filter(|c| c.active && !(c.talkgroup.is_empty() && c.source.is_empty()))
        {
            let key = (c.slot, c.protocol.clone());
            seen.push(key.clone());
            let changed = open.get(&key).is_some_and(|o| {
                (!o.talkgroup.is_empty() && !c.talkgroup.is_empty() && o.talkgroup != c.talkgroup)
                    || (!o.source.is_empty() && !c.source.is_empty() && o.source != c.source)
            });
            if changed {
                if let Some(o) = open.remove(&key) {
                    close(&conn, &o, now);
                }
            }
            match open.get_mut(&key) {
                Some(o) => {
                    // Fill in details that arrive after the call started.
                    if (o.talkgroup.is_empty() && !c.talkgroup.is_empty())
                        || (o.source.is_empty() && !c.source.is_empty())
                        || (c.encrypted && !o.encrypted)
                    {
                        if o.talkgroup.is_empty() {
                            o.talkgroup = c.talkgroup.clone();
                        }
                        if o.source.is_empty() {
                            o.source = c.source.clone();
                        }
                        o.encrypted |= c.encrypted;
                        let _ = conn.execute(
                            "UPDATE calls SET talkgroup = ?1, source = ?2, encrypted = ?3 WHERE id = ?4",
                            params![o.talkgroup, o.source, o.encrypted, o.id],
                        );
                    }
                }
                None => {
                    let access = if c.access_kind.is_empty() {
                        String::new()
                    } else {
                        format!("{} {}", c.access_kind, c.access_value)
                    };
                    let res = conn.execute(
                        "INSERT INTO calls (start_ms, freq_hz, protocol, talkgroup, source, access, slot, encrypted, emergency)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                        params![now, freq_hz, c.protocol, c.talkgroup, c.source, access, c.slot, c.encrypted, c.emergency],
                    );
                    if res.is_ok() {
                        open.insert(
                            key,
                            OpenCall {
                                id: conn.last_insert_rowid(),
                                start: now,
                                talkgroup: c.talkgroup.clone(),
                                source: c.source.clone(),
                                ber_sum: 0.0,
                                ber_n: 0,
                                encrypted: c.encrypted,
                            },
                        );
                    }
                }
            }
        }
        let ended: Vec<_> = open.keys().filter(|k| !seen.contains(k)).cloned().collect();
        for k in ended {
            if let Some(o) = open.remove(&k) {
                close(&conn, &o, now);
            }
        }
    }

    pub fn on_aprs(&self, p: &AprsPacket) {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO aprs (time_ms, freq_hz, source, dest, path, kind, lat, lon, symbol, name, text, raw)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![p.time_ms, p.freq_hz, p.source, p.dest, p.path, p.kind, p.lat, p.lon, p.symbol, p.name, p.text, p.raw],
        );
    }

    /// APRS packets, newest first. `text` matches station, name and text.
    pub fn aprs_query(&self, f: &Filter) -> Result<Vec<AprsPacket>, String> {
        use rusqlite::types::Value;
        let mut conds = Vec::new();
        let mut args: Vec<Value> = Vec::new();
        if f.from_ms > 0 {
            conds.push("time_ms >= ?");
            args.push(Value::Integer(f.from_ms));
        }
        if !f.protocol.is_empty() {
            conds.push("kind = ?");
            args.push(Value::Text(f.protocol.clone()));
        }
        let text = f.text.trim();
        if !text.is_empty() {
            conds.push("(source LIKE ? OR name LIKE ? OR text LIKE ?)");
            for _ in 0..3 {
                args.push(Value::Text(format!("%{text}%")));
            }
        }
        let sql = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let limit = if f.limit == 0 {
            500
        } else {
            f.limit.min(10_000)
        };
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT time_ms, freq_hz, source, dest, path, kind, lat, lon, symbol, name, text, raw
                 FROM aprs {sql} ORDER BY time_ms DESC LIMIT {limit}"
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params_from_iter(args.iter()), |r| {
                Ok(AprsPacket {
                    time_ms: r.get(0)?,
                    freq_hz: r.get(1)?,
                    source: r.get(2)?,
                    dest: r.get(3)?,
                    path: r.get(4)?,
                    kind: r.get(5)?,
                    lat: r.get(6)?,
                    lon: r.get(7)?,
                    symbol: r.get(8)?,
                    name: r.get(9)?,
                    text: r.get(10)?,
                    raw: r.get(11)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    /// Adds a BER sample to every call on air.
    pub fn on_quality(&self, q: &QualityInfo) {
        if let Some(b) = q.ber_pct {
            for o in self.open.lock().unwrap().values_mut() {
                o.ber_sum += b as f64;
                o.ber_n += 1;
            }
        }
    }

    /// Closes every call on air (receiver stopped).
    pub fn close_all(&self) {
        let now = now_ms();
        let conn = self.conn.lock().unwrap();
        for (_, o) in self.open.lock().unwrap().drain() {
            close(&conn, &o, now);
        }
    }

    pub fn query(&self, f: &Filter) -> Result<Vec<CallRow>, String> {
        let (sql, args) = where_clause(f);
        let limit = if f.limit == 0 {
            500
        } else {
            f.limit.min(10_000)
        };
        let now = now_ms();
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT id, start_ms, end_ms, freq_hz, protocol, talkgroup, source, access, slot, encrypted, emergency, ber_pct
                 FROM calls {sql} ORDER BY start_ms DESC LIMIT {limit}"
            ))
            .map_err(|e| e.to_string())?;
        let open = self.open.lock().unwrap();
        let rows = stmt
            .query_map(params_from_iter(args.iter()), |r| {
                let id: i64 = r.get(0)?;
                let start: i64 = r.get(1)?;
                let end: Option<i64> = r.get(2)?;
                let live = open.values().find(|o| o.id == id);
                let ber = r.get::<_, Option<f64>>(11)?.or_else(|| {
                    live.filter(|o| o.ber_n > 0)
                        .map(|o| o.ber_sum / o.ber_n as f64)
                });
                Ok(CallRow {
                    id,
                    start_ms: start,
                    duration_ms: end.unwrap_or(now) - start,
                    freq_hz: r.get(3)?,
                    protocol: r.get(4)?,
                    talkgroup: r.get(5)?,
                    source: r.get(6)?,
                    access: r.get(7)?,
                    slot: r.get(8)?,
                    encrypted: r.get(9)?,
                    emergency: r.get(10)?,
                    ber_pct: ber,
                    active: end.is_none(),
                    count: 1,
                    last_ms: start,
                })
            })
            .map_err(|e| e.to_string())?;
        let rows: Vec<CallRow> = rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
        Ok(if f.group { group(rows) } else { rows })
    }

    /// Writes the filtered log as CSV (UTF-8 with BOM so Excel shows Turkish letters).
    pub fn export_csv(&self, f: &Filter, path: &Path) -> Result<usize, String> {
        let rows = self.query(&Filter {
            limit: 10_000,
            ..f.clone()
        })?;
        let mut out = String::from(
            "\u{feff}Zaman;İlk;Adet;Frekans (MHz);Protokol;TG;ID;Erişim;Slot;Süre (sn);BER %;Şifreli;Acil\r\n",
        );
        for r in &rows {
            out.push_str(&format!(
                "{};{};{};{};{};{};{};{};{};{};{};{};{}\r\n",
                local_time(r.last_ms),
                local_time(r.start_ms),
                r.count,
                text_cell(&format!("{:.5}", r.freq_hz as f64 / 1e6)),
                csv(&r.protocol),
                csv(&r.talkgroup),
                csv(&r.source),
                csv(&r.access),
                r.slot,
                text_cell(&format!("{:.1}", r.duration_ms as f64 / 1000.0)),
                r.ber_pct
                    .map(|b| text_cell(&format!("{b:.1}")))
                    .unwrap_or_default(),
                if r.encrypted { "evet" } else { "" },
                if r.emergency { "evet" } else { "" },
            ));
        }
        std::fs::write(path, out).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        Ok(rows.len())
    }
}

fn close(conn: &Connection, o: &OpenCall, now: i64) {
    let ber = (o.ber_n > 0).then(|| o.ber_sum / o.ber_n as f64);
    let _ = conn.execute(
        "UPDATE calls SET end_ms = ?1, ber_pct = ?2 WHERE id = ?3",
        params![now.max(o.start), ber, o.id],
    );
}

fn where_clause(f: &Filter) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;
    let mut conds = Vec::new();
    let mut args: Vec<Value> = Vec::new();
    if f.from_ms > 0 {
        conds.push("start_ms >= ?");
        args.push(Value::Integer(f.from_ms));
    }
    if f.to_ms > 0 {
        conds.push("start_ms <= ?");
        args.push(Value::Integer(f.to_ms));
    }
    if !f.protocol.is_empty() {
        conds.push("protocol LIKE ?");
        args.push(Value::Text(format!("{}%", f.protocol)));
    }
    let text = f.text.trim();
    if !text.is_empty() {
        conds.push("(talkgroup LIKE ? OR source LIKE ? OR printf('%.4f', freq_hz / 1e6) LIKE ?)");
        let pat = format!("%{text}%");
        for _ in 0..3 {
            args.push(Value::Text(pat.clone()));
        }
    }
    let sql = if conds.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conds.join(" AND "))
    };
    (sql, args)
}

/// Merges back-to-back rows (newest first) of the same talker on the same channel.
fn group(rows: Vec<CallRow>) -> Vec<CallRow> {
    let mut out: Vec<CallRow> = Vec::new();
    for r in rows {
        if let Some(g) = out.last_mut() {
            let same = g.freq_hz == r.freq_hz
                && g.protocol == r.protocol
                && g.talkgroup == r.talkgroup
                && g.source == r.source
                && g.access == r.access;
            if same && g.start_ms - (r.start_ms + r.duration_ms) <= GROUP_GAP_MS {
                let ber = match (g.ber_pct, r.ber_pct) {
                    (Some(a), Some(b)) => {
                        let (wa, wb) = (g.duration_ms.max(1) as f64, r.duration_ms.max(1) as f64);
                        Some((a * wa + b * wb) / (wa + wb))
                    }
                    (a, b) => a.or(b),
                };
                g.start_ms = r.start_ms;
                g.duration_ms += r.duration_ms;
                g.count += r.count;
                g.ber_pct = ber;
                g.encrypted |= r.encrypted;
                g.emergency |= r.emergency;
                continue;
            }
        }
        out.push(r);
    }
    out
}

/// A cell Excel keeps exactly as written (no "433.5", no locale reinterpretation).
fn text_cell(s: &str) -> String {
    format!("=\"{s}\"")
}

fn csv(s: &str) -> String {
    if s.contains([';', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// "2026-11-30 22:41:05" in local time (via SQLite, which knows the time zone).
fn local_time(ms: i64) -> String {
    Connection::open_in_memory()
        .and_then(|c| {
            c.query_row(
                "SELECT datetime(?1 / 1000, 'unixepoch', 'localtime')",
                [ms],
                |r| r.get::<_, String>(0),
            )
        })
        .unwrap_or_else(|_| ms.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(slot: u8, tg: &str, src: &str, active: bool) -> CallInfo {
        CallInfo {
            slot,
            active,
            protocol: "DMR".into(),
            talkgroup: tg.into(),
            source: src.into(),
            access_kind: "CC".into(),
            access_value: "1".into(),
            encrypted: false,
            emergency: false,
            elapsed_ms: 0,
        }
    }

    #[test]
    fn logs_one_row_per_call() {
        let log = CallLog::in_memory();
        log.on_calls(&[call(1, "1", "", true)], 433_500_000);
        // Source shows up later: same call, filled in.
        log.on_calls(&[call(1, "1", "2001", true)], 433_500_000);
        log.on_quality(&QualityInfo {
            voice_ok_pct: None,
            ber_pct: Some(2.0),
        });
        log.on_quality(&QualityInfo {
            voice_ok_pct: None,
            ber_pct: Some(4.0),
        });
        let live = log.query(&Filter::default()).unwrap();
        assert_eq!(live.len(), 1);
        assert!(live[0].active);
        log.on_calls(&[call(1, "1", "2001", false)], 433_500_000);
        // A different talker on the same slot is a new call.
        log.on_calls(&[call(1, "9", "3105", true)], 433_500_000);
        log.close_all();

        let rows = log.query(&Filter::default()).unwrap();
        assert_eq!(rows.len(), 2, "{rows:?}");
        let first = rows.iter().find(|r| r.talkgroup == "1").unwrap();
        assert_eq!(first.source, "2001");
        assert_eq!(first.access, "CC 1");
        assert_eq!(first.ber_pct, Some(3.0));
        assert!(!first.active);

        let found = log
            .query(&Filter {
                text: "3105".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(found.len(), 1);
        let by_freq = log
            .query(&Filter {
                text: "433.5".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(by_freq.len(), 2);
        let p25 = log
            .query(&Filter {
                protocol: "P25".into(),
                ..Default::default()
            })
            .unwrap();
        assert!(p25.is_empty());
    }

    #[test]
    fn groups_back_to_back_transmissions() {
        let log = CallLog::in_memory();
        for _ in 0..3 {
            log.on_calls(&[call(1, "1", "2001", true)], 433_500_000);
            log.on_calls(&[], 433_500_000);
        }
        log.on_calls(&[call(1, "1", "3105", true)], 433_500_000);
        log.close_all();
        assert_eq!(log.query(&Filter::default()).unwrap().len(), 4);
        let g = log
            .query(&Filter {
                group: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(g.len(), 2, "{g:?}");
        assert_eq!((g[0].source.as_str(), g[0].count), ("3105", 1));
        assert_eq!((g[1].source.as_str(), g[1].count), ("2001", 3));
        assert!(g[1].last_ms >= g[1].start_ms);
    }
}
