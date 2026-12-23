#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use sally::adb::{pick_scrcpy_folder, ScrcpyFolderInfo};
use sally::hit_test::Rect;
use sally::log::{init_file_appender, LogEntry, LogRing, RingLayer};
use sally::overlay::{apply_flags, place_top_right, spawn_hit_test, OverlayDiag, OverlayState};
use sally::session::SessionManager;
use sally::status::StatusSnapshot;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Manager, State};
use tracing_subscriber::prelude::*;

const OVERLAY_LABEL: &str = "overlay";

#[tauri::command]
fn set_interactive_rects(rects: Vec<Rect>, state: State<'_, Arc<OverlayState>>) {
    *state.rects.lock().unwrap_or_else(|e| e.into_inner()) = rects;
}

#[tauri::command]
fn get_diag(state: State<'_, Arc<OverlayState>>) -> OverlayDiag {
    state.diag.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[tauri::command]
fn get_status(session: State<'_, Arc<SessionManager>>) -> StatusSnapshot {
    session.current_status()
}

#[tauri::command]
fn get_logs(ring: State<'_, Arc<LogRing>>) -> Vec<LogEntry> {
    ring.entries()
}

#[tauri::command]
fn choose_scrcpy_folder(
    app: AppHandle,
    session: State<'_, Arc<SessionManager>>,
) -> Result<Option<ScrcpyFolderInfo>, String> {
    let Some(path) = pick_scrcpy_folder() else {
        return Ok(None);
    };
    let info = session.set_scrcpy_folder(&path)?;
    save_saved_folder(&app, &info.folder);
    Ok(Some(info))
}

#[tauri::command]
fn select_device(serial: String, session: State<'_, Arc<SessionManager>>) {
    session.set_preferred_serial(Some(serial));
}

#[tauri::command]
fn report_decoder_unsupported(session: State<'_, Arc<SessionManager>>) {
    session.report_decoder_unsupported();
}

#[tauri::command]
fn start_stream(
    app: AppHandle,
    channel: Channel<InvokeResponseBody>,
    session: State<'_, Arc<SessionManager>>,
) -> Result<(), String> {
    session.inner().start(app, channel)
}

#[tauri::command]
fn stop_stream(session: State<'_, Arc<SessionManager>>) {
    session.stop();
}

#[tauri::command]
fn close_app(app: AppHandle, session: State<'_, Arc<SessionManager>>) {
    session.stop();
    app.exit(0);
}

fn config_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|d| d.join("sally-config.json"))
}

fn load_saved_folder(app: &AppHandle) -> Option<PathBuf> {
    let p = config_path(app)?;
    let raw = std::fs::read_to_string(p).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    v.get("scrcpyFolder")
        .and_then(|s| s.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
}

fn save_saved_folder(app: &AppHandle, folder: &str) {
    let Some(p) = config_path(app) else { return };
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let json = serde_json::json!({ "scrcpyFolder": folder }).to_string();
    let _ = std::fs::write(p, json);
}

fn main() {
    let ring = Arc::new(LogRing::default());
    let log_dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("sally")
        .join("logs");
    let _log_guard = match init_file_appender(&log_dir) {
        Ok((non_blocking, guard)) => {
            let sub = tracing_subscriber::registry()
                .with(RingLayer::new(Arc::clone(&ring)))
                .with(
                    tracing_subscriber::fmt::layer()
                        .with_ansi(false)
                        .with_writer(non_blocking),
                );
            let _ = tracing::subscriber::set_global_default(sub);
            Some(guard)
        }
        Err(_) => {
            let sub = tracing_subscriber::registry().with(RingLayer::new(Arc::clone(&ring)));
            let _ = tracing::subscriber::set_global_default(sub);
            None
        }
    };

    let overlay_state = Arc::new(OverlayState::default());
    let session = Arc::new(SessionManager::default());

    let ov_setup = Arc::clone(&overlay_state);
    let ses_setup = Arc::clone(&session);
    let ses_exit = Arc::clone(&session);

    tauri::Builder::default()
        .manage(ring)
        .manage(overlay_state)
        .manage(session)
        .invoke_handler(tauri::generate_handler![
            set_interactive_rects,
            get_diag,
            get_status,
            get_logs,
            choose_scrcpy_folder,
            select_device,
            report_decoder_unsupported,
            start_stream,
            stop_stream,
            close_app
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            ses_setup.attach_app(handle.clone());
            if let Some(folder) = load_saved_folder(&handle) {
                let _ = ses_setup.set_scrcpy_folder(&folder);
            }
            let window = app
                .get_webview_window(OVERLAY_LABEL)
                .expect("overlay window missing");
            apply_flags(&window, &ov_setup);
            place_top_right(&window);
            spawn_hit_test(window, Arc::clone(&ov_setup), Arc::clone(&ses_setup));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build sally")
        .run(move |_app, event| {
            if let tauri::RunEvent::ExitRequested { .. } = event {
                ses_exit.stop();
            }
        });
}
