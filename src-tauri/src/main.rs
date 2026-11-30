#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod control;

use control::commands::*;
use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let file = app.path().app_data_dir()?.join("settings.json");
            app.manage(control::App::load(file));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_devices,
            set_source,
            set_capture_mode,
            set_game_fps,
            set_hdr_source,
            set_frame_gen,
            set_fullscreen,
            start,
            stop
        ])
        .run(tauri::generate_context!())
        .expect("failed to start Horus");
}
