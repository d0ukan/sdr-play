//! Native window menu. Item ids are sent to the UI as the "menu" event, which
//! performs the action (the UI owns the state the actions depend on).

use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Runtime};

/// (id, label, accelerator)
type Item = (&'static str, &'static str, Option<&'static str>);

const FILE: &[Item] = &[
    ("start", "Başlat / durdur", Some("F5")),
    ("record", "Ham sinyal kaydı başlat / durdur", None),
    (
        "save_channel",
        "Frekansı kanal olarak kaydet",
        Some("CmdOrCtrl+S"),
    ),
    ("-", "", None),
    (
        "export_csv",
        "Çağrı kaydını CSV'ye aktar",
        Some("CmdOrCtrl+E"),
    ),
    ("open_logs", "Kayıt klasörünü aç", None),
    ("open_recordings", "Ham sinyal klasörünü aç", None),
    ("-", "", None),
    ("quit", "Çıkış", Some("CmdOrCtrl+Q")),
];

const VIEW: &[Item] = &[
    ("log", "Çağrı kaydı", Some("CmdOrCtrl+L")),
    ("aprs", "APRS", Some("CmdOrCtrl+P")),
    ("settings", "Ayarlar", Some("CmdOrCtrl+,")),
    ("-", "", None),
    ("zoom_in", "Spektrumu yakınlaştır", Some("CmdOrCtrl+Up")),
    ("zoom_out", "Spektrumu uzaklaştır", Some("CmdOrCtrl+Down")),
    ("zoom_reset", "Görünümü sıfırla", Some("CmdOrCtrl+0")),
];

const MODE: &[Item] = &[
    ("mode_digital", "Dijital", Some("CmdOrCtrl+1")),
    ("mode_nfm", "FM", Some("CmdOrCtrl+2")),
    ("mode_am", "AM", Some("CmdOrCtrl+3")),
    ("mode_wfm", "Radyo (geniş FM)", Some("CmdOrCtrl+4")),
    ("-", "", None),
    ("aprs_tune", "APRS frekansına git", None),
];

const SCAN: &[Item] = &[
    ("scan", "Taramayı başlat / durdur", Some("F6")),
    ("scan_skip", "Bu frekansı atla", Some("F7")),
    ("-", "", None),
    ("clear_lockouts", "Kilitli frekansları temizle", None),
];

const HELP: &[Item] = &[("shortcuts", "Klavye kısayolları", None)];

pub fn build<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let sub = |title: &str, items: &[Item]| -> tauri::Result<_> {
        let mut b = SubmenuBuilder::new(app, title);
        for &(id, label, accel) in items {
            if id == "-" {
                b = b.separator();
                continue;
            }
            let mut item = MenuItemBuilder::with_id(id, label);
            if let Some(a) = accel {
                item = item.accelerator(a);
            }
            b = b.item(&item.build(app)?);
        }
        b.build()
    };
    MenuBuilder::new(app)
        .item(&sub("Dosya", FILE)?)
        .item(&sub("Görünüm", VIEW)?)
        .item(&sub("Mod", MODE)?)
        .item(&sub("Tarama", SCAN)?)
        .item(&sub("Yardım", HELP)?)
        .build()
}

pub fn handle<R: Runtime>(app: &AppHandle<R>, id: &str) {
    if id == "quit" {
        app.exit(0);
        return;
    }
    let _ = app.emit("menu", id.to_string());
}
