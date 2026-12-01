#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod control;

use control::commands::*;
use tauri::Manager;
use tauri_plugin_log::{Target, TargetKind};

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            // `horus.log` next to the settings: what the maintainer sends back from the PC.
            app.handle().plugin(
                tauri_plugin_log::Builder::new()
                    .clear_targets()
                    .target(Target::new(TargetKind::Folder {
                        path: dir.clone(),
                        file_name: Some("horus".into()),
                    }))
                    .level(log::LevelFilter::Info)
                    .build(),
            )?;
            let default_hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                log::error!("{info}");
                default_hook(info);
            }));
            log::info!("Horus {} started", env!("CARGO_PKG_VERSION"));
            app.manage(control::App::load(dir.join("settings.json")));
            if let Err(e) = app.state::<control::App>().watch_devices(app.handle()) {
                log::error!("{e}");
            }
            app.state::<control::App>()
                .check_frame_gen(app.handle(), false);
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
        .build(tauri::generate_context!())
        .expect("failed to start Horus")
        .run(|handle, event| {
            // The control window closed: stop capture, which closes the video window.
            if let tauri::RunEvent::Exit = event {
                handle.state::<control::App>().shutdown();
            }
        });
}
