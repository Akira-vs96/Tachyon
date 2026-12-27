#![cfg_attr(not(test), deny(clippy::unwrap_used))]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard;
mod commands;
mod logging;
mod state;

use std::sync::Arc;

use state::GuiState;
use tauri::{DragDropEvent, Emitter, Manager, WindowEvent};

fn main() {
    let log_path = logging::init_logging();

    let gui_state = Arc::new(GuiState::init());
    let enable_clipboard = gui_state.config.clipboard_monitor;

    let app = tauri::Builder::default()
        .manage(gui_state)
        .invoke_handler(tauri::generate_handler![
            commands::list_downloads,
            commands::start_download,
            commands::cancel_download,
            commands::list_packages,
            commands::install_package,
            commands::remove_package,
            commands::get_env_status,
            commands::sample_processes,
            commands::run_route_benchmark,
            commands::toggle_proxy,
            commands::set_warp_connection,
        ])
        .setup(move |app| {
            match app.path().app_data_dir() {
                Ok(dir) => tracing::info!(app_data_dir = %dir.display(), "Tauri app setup complete"),
                Err(err) => tracing::warn!("unable to resolve Tauri app_data_dir: {err}"),
            }
            if enable_clipboard {
                clipboard::spawn_clipboard_watcher(app.handle().clone());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) = event {
                let strings: Vec<String> = paths
                    .iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect();
                let _ = window.emit("files-dropped", strings);
            }
        })
        .run(tauri::generate_context!());

    if let Err(err) = app {
        tracing::error!("failed to run Tachyon GUI: {err}");
        logging::append_log_line(&log_path, "FATAL", &format!("failed to run Tachyon GUI: {err}"));
        eprintln!("failed to run Tachyon GUI: {err}");
    }
}
