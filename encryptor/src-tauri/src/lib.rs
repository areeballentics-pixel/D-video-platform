// lib.rs — Tauri builder + IPC handler registration.

pub mod api_client;
pub mod commands;
pub mod errors;
pub mod jobs;
pub mod keystore;
pub mod mp4_probe;
pub mod compress;
mod performance;
pub mod pipeline;
pub mod state;

use crate::state::AppState;


/// Build and run the SVP Encryptor Tauri app.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app_state = AppState::new().expect("failed to initialize AppState");

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::login,
            commands::register_encryptor,
            commands::refresh_master_key,
            commands::logout,
            commands::forget_master_key,
            commands::start_encryption_job,
            commands::list_jobs,
            commands::cancel_job,
            commands::pause_job,
            commands::submit_download_urls,
            commands::set_settings,
            commands::get_app_version,
            commands::check_ffmpeg_status,
            commands::get_device_info,
            commands::get_api_auth,
            commands::start_folder_batch,
            commands::get_watched_folders,
            commands::add_watched_folder,
            commands::toggle_watched_folder,
            commands::remove_watched_folder,
            commands::scan_watched_folders_now,
        ])
        .setup(|app| {
            env_logger::init();
            log::info!("SVP Encryptor v{} started", env!("CARGO_PKG_VERSION"));

            // Background auto-watch folder scanner (Req 5)
            let app_for_watcher = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(20));
                loop {
                    interval.tick().await;
                    let _ = commands::scan_watched_folders_internal(&app_for_watcher, false).await;
                }
            });

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
