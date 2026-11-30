//! Persistent call log (SQLite). One row per call: who talked on which
//! frequency and protocol, for how long, and how clean the decode was.

use crate::decoder::{CallInfo, QualityInfo};
use rusqlite::{params, params_from_iter, Connection};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Log directory: `SDR_PLAY_LOG_DIR`, else `logs/` next to the project (kept off C:).
pub fn log_dir() -> PathBuf {
    std::env::var("SDR_PLAY_LOG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("logs"))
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
}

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
            std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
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
             -- Calls left open by a crash or a power cut are closed at their start.
             UPDATE calls SET end_ms = start_ms WHERE end_ms IS NULL;",
        )
        .map_err(|e| format!("call log setup failed: {e}"))?;
        Ok(Self { conn: Mutex::new(conn), open: Mutex::new(HashMap::new()) })
    }

    /// Feeds the decoder's current call list; opens and closes rows as calls start and end.
    pub fn on_calls(&self, calls: &[CallInfo], freq_hz: u32) {
        let now = now_ms();
        let conn = self.conn.lock().unwrap();
        let mut open = self.open.lock().unwrap();
        let mut seen = Vec::new();
        for c in calls.iter().filter(|c| c.active && !(c.talkgroup.is_empty() && c.source.is_empty())) {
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
        let limit = if f.limit == 0 { 500 } else { f.limit.min(10_000) };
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
                    live.filter(|o| o.ber_n > 0).map(|o| o.ber_sum / o.ber_n as f64)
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
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    /// Writes the filtered log as CSV (UTF-8 with BOM so Excel shows Turkish letters).
    pub fn export_csv(&self, f: &Filter, path: &Path) -> Result<usize, String> {
        let rows = self.query(&Filter { limit: 10_000, ..f.clone() })?;
        let mut out = String::from("\u{feff}Zaman;Frekans (MHz);Protokol;TG;ID;Erişim;Slot;Süre (sn);BER %;Şifreli;Acil\r\n");
        for r in &rows {
            out.push_str(&format!(
                "{};{:.5};{};{};{};{};{};{:.1};{};{};{}\r\n",
                local_time(r.start_ms),
                r.freq_hz as f64 / 1e6,
                csv(&r.protocol),
                csv(&r.talkgroup),
                csv(&r.source),
                csv(&r.access),
                r.slot,
                r.duration_ms as f64 / 1000.0,
                r.ber_pct.map(|b| format!("{b:.1}")).unwrap_or_default(),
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
    let _ = conn.execute("UPDATE calls SET end_ms = ?1, ber_pct = ?2 WHERE id = ?3", params![now.max(o.start), ber, o.id]);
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
    let sql = if conds.is_empty() { String::new() } else { format!("WHERE {}", conds.join(" AND ")) };
    (sql, args)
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
            c.query_row("SELECT datetime(?1 / 1000, 'unixepoch', 'localtime')", [ms], |r| r.get::<_, String>(0))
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
        log.on_quality(&QualityInfo { voice_ok_pct: None, ber_pct: Some(2.0) });
        log.on_quality(&QualityInfo { voice_ok_pct: None, ber_pct: Some(4.0) });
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

        let found = log.query(&Filter { text: "3105".into(), ..Default::default() }).unwrap();
        assert_eq!(found.len(), 1);
        let by_freq = log.query(&Filter { text: "433.5".into(), ..Default::default() }).unwrap();
        assert_eq!(by_freq.len(), 2);
        let p25 = log.query(&Filter { protocol: "P25".into(), ..Default::default() }).unwrap();
        assert!(p25.is_empty());
    }
}
