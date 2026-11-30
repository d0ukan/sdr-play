pub mod aprs;
pub mod audio;
pub mod calllog;
pub mod decoder;
pub mod device;
pub mod dsp;
pub mod engine;
pub mod ident;
pub mod scanner;

mod commands;
mod menu;

pub fn run() {
    tauri::Builder::default()
        .manage(commands::AppState::default())
        .setup(|app| {
            let menu = menu::build(app.handle())?;
            app.set_menu(menu)?;
            Ok(())
        })
        .on_menu_event(|app, event| menu::handle(app, event.id().as_ref()))
        .invoke_handler(tauri::generate_handler![
            commands::list_devices,
            commands::start,
            commands::stop,
            commands::set_tuning,
            commands::set_gain,
            commands::set_ppm,
            commands::set_fft_size,
            commands::set_mode,
            commands::set_squelch,
            commands::set_volume,
            commands::start_scan,
            commands::stop_scan,
            commands::scan_skip,
            commands::set_scan_threshold,
            commands::set_protocols,
            commands::log_query,
            commands::aprs_query,
            commands::set_aprs,
            commands::open_map,
            commands::log_export,
            commands::open_log_dir,
            commands::open_recordings_dir,
            commands::set_lockouts,
            commands::start_recording,
            commands::stop_recording,
        ])
        .run(tauri::generate_context!())
        .expect("error while running sdr-play");
}
