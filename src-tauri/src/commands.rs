//! Tauri commands exposed to the UI.

use crate::calllog::{self, CallLog, CallRow, Filter};
use crate::decoder::ApiEvent;
use crate::device::{self, DeviceInfo, RtlSdr};
use crate::dsp::demod::Mode;
use crate::engine::{Command, Engine, EngineConfig, ScanEvent};
use crate::scanner::ScanConfig;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, State};

#[derive(Default)]
pub struct AppState {
    engine: Mutex<Option<Engine>>,
    log: Mutex<Option<Arc<CallLog>>>,
}

impl AppState {
    /// The call log, opened on first use.
    fn log(&self) -> Result<Arc<CallLog>, String> {
        let mut g = self.log.lock().unwrap();
        if g.is_none() {
            *g = Some(Arc::new(CallLog::open(
                &calllog::log_dir().join("calls.db"),
            )?));
        }
        Ok(g.as_ref().unwrap().clone())
    }

    fn stop_engine(&self) {
        *self.engine.lock().unwrap() = None;
        if let Some(l) = self.log.lock().unwrap().as_ref() {
            l.close_all();
        }
    }

    fn send(&self, cmd: Command) -> Result<(), String> {
        let guard = self.engine.lock().unwrap();
        match guard.as_ref() {
            Some(e) if e.is_running() => e.send(cmd),
            _ => Err("receiver is not running".into()),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartArgs {
    pub device_index: u32,
    #[serde(flatten)]
    pub config: EngineConfig,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartInfo {
    pub tuner: String,
    /// Tenths of a dB.
    pub gains: Vec<i32>,
    pub sample_rate: u32,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct EngineMessage {
    message: String,
    fatal: bool,
}

#[tauri::command]
pub fn list_devices() -> Vec<DeviceInfo> {
    device::list_devices()
}

#[tauri::command]
pub fn start(
    app: AppHandle,
    state: State<'_, AppState>,
    args: StartArgs,
    on_frame: Channel,
) -> Result<StartInfo, String> {
    // Close any previous session first so the device is free.
    state.stop_engine();
    let mut guard = state.engine.lock().unwrap();
    let log = state.log()?;
    let listen = Arc::new(AtomicU32::new(0));
    let mut config = args.config;
    config.listen_hz = Some(listen.clone());
    let (aprs_log, aprs_app) = (log.clone(), app.clone());
    let ident_app = app.clone();
    config.on_ident = Some(crate::ident::IdentSink(Arc::new(move |id| {
        let _ = ident_app.emit("signal-ident", id);
    })));
    config.on_aprs = Some(crate::aprs::AprsSink(Arc::new(move |p| {
        aprs_log.on_aprs(&p);
        let _ = aprs_app.emit("aprs-packet", p);
    })));

    let dev = RtlSdr::open(args.device_index)?;
    let tuner = dev.tuner_name().to_string();
    let gains = dev.tuner_gains();
    let sample_rate = config.sample_rate;

    let calls_app = app.clone();
    let scan_app = app.clone();
    let engine = Engine::start(
        dev,
        config,
        Box::new(move |frame| {
            let _ = on_frame.send(InvokeResponseBody::Raw(frame.to_bytes()));
        }),
        Box::new(move |message, fatal| {
            let _ = app.emit("engine-message", EngineMessage { message, fatal });
        }),
        Arc::new(move |ev: ApiEvent| {
            let _ = match ev {
                ApiEvent::Calls(calls) => {
                    log.on_calls(&calls, listen.load(Ordering::Relaxed));
                    calls_app.emit("decoder-calls", calls)
                }
                ApiEvent::Quality(q) => {
                    log.on_quality(&q);
                    calls_app.emit("decoder-quality", q)
                }
            };
        }),
        Box::new(move |ev: ScanEvent| {
            let _ = scan_app.emit("scan-event", ev);
        }),
    )?;
    *guard = Some(engine);
    Ok(StartInfo {
        tuner,
        gains,
        sample_rate,
    })
}

#[tauri::command]
pub fn stop(state: State<'_, AppState>) {
    state.stop_engine();
}

#[tauri::command]
pub fn aprs_query(
    state: State<'_, AppState>,
    filter: Filter,
) -> Result<Vec<crate::aprs::AprsPacket>, String> {
    state.log()?.aprs_query(&filter)
}

#[tauri::command]
pub fn set_aprs(state: State<'_, AppState>, on: bool) -> Result<(), String> {
    state.send(Command::SetAprs(on))
}

#[tauri::command]
pub fn log_query(state: State<'_, AppState>, filter: Filter) -> Result<Vec<CallRow>, String> {
    state.log()?.query(&filter)
}

/// Exports the filtered log to `logs/cagrilar-<unix>.csv`; returns the file path.
#[tauri::command]
pub fn log_export(state: State<'_, AppState>, filter: Filter) -> Result<String, String> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let dir = calllog::log_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = std::fs::canonicalize(&dir)
        .unwrap_or(dir)
        .join(format!("cagrilar-{ts}.csv"));
    state.log()?.export_csv(&filter, &path)?;
    Ok(path
        .display()
        .to_string()
        .trim_start_matches(r"\\?\")
        .to_string())
}

/// Opens the log folder in the file manager.
#[tauri::command]
pub fn open_log_dir() -> Result<(), String> {
    open_folder(calllog::log_dir())
}

/// Opens the raw I/Q recordings folder in the file manager.
#[tauri::command]
pub fn open_recordings_dir() -> Result<(), String> {
    open_folder(recordings_dir())
}

fn recordings_dir() -> std::path::PathBuf {
    std::env::var("SDR_PLAY_REC_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("recordings")
        })
}

fn open_folder(dir: std::path::PathBuf) -> Result<(), String> {
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
    let shown = dir
        .display()
        .to_string()
        .trim_start_matches(r"\\?\")
        .to_string();
    open_with_shell(&shown)
}

/// Opens a received station's position on OpenStreetMap in the default browser.
#[tauri::command]
pub fn open_map(lat: f64, lon: f64) -> Result<(), String> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err("invalid position".into());
    }
    open_with_shell(&format!(
        "https://www.openstreetmap.org/?mlat={lat:.5}&mlon={lon:.5}#map=14/{lat:.5}/{lon:.5}"
    ))
}

/// Folder or URL -> the system's default handler.
fn open_with_shell(target: &str) -> Result<(), String> {
    #[cfg(windows)]
    let opener = "explorer";
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let opener = "xdg-open";
    std::process::Command::new(opener)
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_tuning(
    state: State<'_, AppState>,
    center_hz: u32,
    vfo_offset_hz: i32,
) -> Result<(), String> {
    state.send(Command::SetTuning {
        center_hz,
        vfo_offset_hz,
    })
}

#[tauri::command]
pub fn set_gain(state: State<'_, AppState>, gain: Option<i32>) -> Result<(), String> {
    state.send(Command::SetGain(gain))
}

#[tauri::command]
pub fn set_ppm(state: State<'_, AppState>, ppm: i32) -> Result<(), String> {
    state.send(Command::SetPpm(ppm))
}

#[tauri::command]
pub fn set_fft_size(state: State<'_, AppState>, size: usize) -> Result<(), String> {
    state.send(Command::SetFftSize(size))
}

#[tauri::command]
pub fn set_mode(state: State<'_, AppState>, mode: Mode) -> Result<(), String> {
    state.send(Command::SetMode(mode))
}

#[tauri::command]
pub fn set_squelch(state: State<'_, AppState>, squelch_db: Option<f32>) -> Result<(), String> {
    state.send(Command::SetSquelch(squelch_db))
}

/// Starts a raw I/Q recording. The file name carries the tuning so it can be replayed:
/// `<center_hz>_<vfo_offset_hz>_<unix_time>.iq` (u8 interleaved, sample rate 2.4 MS/s).
#[tauri::command]
pub fn start_recording(
    state: State<'_, AppState>,
    center_hz: u32,
    vfo_offset_hz: i32,
) -> Result<String, String> {
    let dir = recordings_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = dir.join(format!("{center_hz}_{vfo_offset_hz}_{ts}.iq"));
    let shown = std::fs::canonicalize(&dir)
        .unwrap_or(dir)
        .join(path.file_name().unwrap());
    state.send(Command::StartRecording(path))?;
    Ok(shown
        .display()
        .to_string()
        .trim_start_matches(r"\\?\")
        .to_string())
}

#[tauri::command]
pub fn stop_recording(state: State<'_, AppState>) -> Result<(), String> {
    state.send(Command::StopRecording)
}

#[tauri::command]
pub fn start_scan(state: State<'_, AppState>, config: ScanConfig) -> Result<(), String> {
    if config.end_hz <= config.start_hz || config.raster_hz == 0 {
        return Err("invalid scan range".into());
    }
    state.send(Command::StartScan(config))
}

#[tauri::command]
pub fn stop_scan(state: State<'_, AppState>) -> Result<(), String> {
    state.send(Command::StopScan)
}

#[tauri::command]
pub fn scan_skip(state: State<'_, AppState>) -> Result<(), String> {
    state.send(Command::ScanSkip)
}

#[tauri::command]
pub fn set_protocols(
    state: State<'_, AppState>,
    protocols: crate::decoder::Protocols,
) -> Result<(), String> {
    state.send(Command::SetProtocols(protocols))
}

#[tauri::command]
pub fn set_scan_threshold(state: State<'_, AppState>, db: f32) -> Result<(), String> {
    state.send(Command::SetScanThreshold(db.clamp(3.0, 40.0)))
}

#[tauri::command]
pub fn set_lockouts(state: State<'_, AppState>, freqs: Vec<u32>) -> Result<(), String> {
    state.send(Command::SetLockouts(freqs))
}

#[tauri::command]
pub fn set_volume(state: State<'_, AppState>, volume: f32) -> Result<(), String> {
    state.send(Command::SetVolume(volume))
}
