//! IEC 61850 Studio: a desktop application for testing real IEC 61850 IEDs and
//! RTUs (MMS client: browse, read and write, reporting, control, automated test
//! scenarios, GOOSE monitoring and publishing) and for simulating IEDs from SCL
//! files (ICD/CID/SCD).
//!
//! This crate is only the window and the command surface: every behaviour lives
//! in `iec61850-studio-core`, which is unit-tested without a GUI. It replaces
//! the Go/Wails shell of `studio/main.go`.

// The console window would otherwise open alongside the app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod commands;
mod shell;

use std::sync::Arc;

use iec61850_studio_core::Studio;
use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // The backend emits events through the window and opens files
            // through the dialog plugin; nothing else of Tauri reaches it.
            let handle = app.handle().clone();
            let studio = Studio::new(
                Arc::new(shell::WindowEvents::new(handle.clone())),
                Arc::new(shell::NativeDialogs::new(handle)),
            );
            app.manage(studio);
            Ok(())
        })
        .on_window_event(|window, event| {
            // Release every association, simulator and GOOSE task before the
            // process exits (Go `shutdown`).
            if let tauri::WindowEvent::Destroyed = event {
                if let Some(studio) = window.try_state::<Arc<Studio>>() {
                    let studio = Arc::clone(&studio);
                    tauri::async_runtime::block_on(async move { studio.shutdown().await });
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            // Log
            commands::get_logs,
            commands::clear_logs,
            commands::export_logs,
            // Files, dialogs and host
            commands::open_scl_dialog,
            commands::save_text_file,
            commands::open_text_file,
            commands::list_interfaces,
            commands::load_profiles,
            commands::save_profiles,
            // Associations
            commands::connect,
            commands::disconnect,
            commands::list_connections,
            commands::discover,
            commands::data_set_directory,
            // Read and write
            commands::read,
            commands::read_many,
            commands::read_detail,
            commands::write,
            // Reporting
            commands::read_rcb,
            commands::set_report,
            commands::general_interrogation,
            commands::write_rcb,
            // Control
            commands::control,
            // Simulators
            commands::inspect_scl,
            commands::start_simulator,
            commands::stop_simulator,
            commands::list_simulators,
            commands::sim_set_options,
            commands::sim_model,
            commands::sim_values,
            commands::sim_set_value,
            // GOOSE
            commands::start_goose_monitor,
            commands::stop_goose_monitor,
            commands::clear_goose_streams,
            commands::goose_streams,
            commands::start_goose_publisher,
            commands::update_goose_publisher,
            commands::goose_publisher_state,
            commands::stop_goose_publisher,
            // Single-line diagram
            commands::sld_from_scl,
            commands::sld_auto,
            commands::sld_read,
            // Test plans
            commands::run_test,
            commands::stop_test,
            commands::export_test_report,
        ])
        .run(tauri::generate_context!())
        .expect("IEC 61850 Studio failed to start");
}
