#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use sally::adb::{adb_connect, adb_pair, ScrcpyFolderInfo};
use sally::control::{analog_scroll_amount, button_scroll_amount};
use sally::hit_test::Rect;
use sally::hotkeys::{self, HotkeyAction, HotkeyState};
use sally::log::{init_file_appender, LogEntry, LogRing, RingLayer};
use sally::overlay::{
    apply_flags, hide_settings_window, restore_geometry, scale_card, set_card_height,
    spawn_hit_test, toggle_settings_window, OverlayDiag, OverlayState,
};
use sally::panic::PanicState;
use sally::session::SessionManager;
use sally::settings_store::{
    LookSettings, QualitySettings, ScrollSettings, Settings, SettingsState, UiSettings,
};
use sally::status::StatusSnapshot;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State};
use tracing_subscriber::prelude::*;

const OVERLAY_LABEL: &str = "overlay";
const RESIZE_STEP_PX: i32 = 48;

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
fn get_failed_hotkeys(hk: State<'_, Arc<HotkeyState>>) -> Vec<String> {
    hk.failed.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[tauri::command]
fn run_checks(
    overlay: State<'_, Arc<OverlayState>>,
    session: State<'_, Arc<SessionManager>>,
    hk: State<'_, Arc<HotkeyState>>,
) -> Vec<serde_json::Value> {
    let ov = overlay
        .diag
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let st = session.current_status();
    let failed_hk = hk.failed.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let folder_ok = session.folder_info().is_some();
    let live = matches!(st.state, sally::status::ConnectionState::Live);

    vec![
        serde_json::json!({
            "label": "scrcpy v5.2 folder & pinned server",
            "ok": folder_ok,
            "detail": if folder_ok { st.adb_version.clone() } else { "adb folder not set".to_string() }
        }),
        serde_json::json!({
            "label": "Phone stream",
            "ok": live,
            "detail": if live { st.device_name } else { st.message }
        }),
        serde_json::json!({
            "label": "Global hotkeys",
            "ok": failed_hk.is_empty(),
            "detail": if failed_hk.is_empty() { "All registered".to_string() } else { failed_hk.join(", ") }
        }),
        serde_json::json!({
            "label": "Capture protection (affinity 17)",
            "ok": ov.protected && ov.affinity == 17,
            "detail": format!("affinity={}", ov.affinity)
        }),
        serde_json::json!({
            "label": "Click-through hit-test loop",
            "ok": ov.hit_running,
            "detail": if ov.hit_running { "Running" } else { "Stopped" }
        }),
    ]
}

#[tauri::command]
fn set_scrcpy_folder(
    path: String,
    settings: State<'_, Arc<SettingsState>>,
    session: State<'_, Arc<SessionManager>>,
) -> Result<ScrcpyFolderInfo, String> {
    let trimmed = path.trim().trim_matches('"').trim_matches('\'').trim();
    if trimmed.is_empty() {
        return Err("Enter the path to the extracted scrcpy v5.2 folder.".to_string());
    }
    let info = session.set_scrcpy_folder(std::path::Path::new(trimmed))?;
    let _ = settings.update_and_save(|s| {
        s.scrcpy_folder = Some(info.folder.clone());
    });
    Ok(info)
}

#[tauri::command]
fn select_device(
    serial: String,
    settings: State<'_, Arc<SettingsState>>,
    session: State<'_, Arc<SessionManager>>,
) {
    session.set_preferred_serial(Some(serial.clone()));
    let _ = settings.update_and_save(|s| {
        s.preferred_serial = Some(serial);
    });
}

#[tauri::command]
fn report_decoder_unsupported(session: State<'_, Arc<SessionManager>>) {
    session.report_decoder_unsupported();
}

#[tauri::command]
fn resize_card(
    height_px: u32,
    aspect: f64,
    app: AppHandle,
    settings: State<'_, Arc<SettingsState>>,
) {
    if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
        set_card_height(&w, settings.inner(), height_px, aspect);
    }
}

#[tauri::command]
fn step_card_size(delta_px: i32, app: AppHandle, settings: State<'_, Arc<SettingsState>>) {
    if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
        scale_card(&w, settings.inner(), delta_px);
    }
}

#[tauri::command]
fn toggle_freeze(app: AppHandle, panic: State<'_, Arc<PanicState>>) -> bool {
    let frozen = panic.toggle_freeze();
    let _ = app.emit("freeze_changed", frozen);
    frozen
}

#[tauri::command]
fn hide_overlay(app: AppHandle, panic: State<'_, Arc<PanicState>>) {
    panic.set_visible(false);
    if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
        let _ = w.hide();
    }
}

#[tauri::command]
fn toggle_settings(app: AppHandle) {
    toggle_settings_window(&app);
}

#[tauri::command]
fn get_settings(settings: State<'_, Arc<SettingsState>>) -> Settings {
    settings.snapshot()
}

#[tauri::command]
fn update_scroll_settings(
    scroll: ScrollSettings,
    app: AppHandle,
    settings: State<'_, Arc<SettingsState>>,
) -> Result<ScrollSettings, String> {
    let mut clean = scroll;
    clean.sanitize();
    settings.update_and_save(|s| {
        s.scroll = clean.clone();
    })?;
    let _ = app.emit("scroll_settings_changed", clean.clone());
    Ok(clean)
}

#[tauri::command]
fn update_quality_settings(
    quality: QualitySettings,
    app: AppHandle,
    settings: State<'_, Arc<SettingsState>>,
    session: State<'_, Arc<SessionManager>>,
) -> Result<QualitySettings, String> {
    let mut clean = quality;
    clean.sanitize();
    settings.update_and_save(|s| {
        s.quality = clean.clone();
    })?;
    session.set_quality(clean.clone());
    session.force_reconnect();
    let _ = app.emit("quality_settings_changed", clean.clone());
    Ok(clean)
}

#[tauri::command]
fn wifi_pair(
    addr: String,
    code: String,
    session: State<'_, Arc<SessionManager>>,
) -> Result<String, String> {
    let info = session
        .folder_info()
        .ok_or_else(|| "adb folder not set".to_string())?;
    adb_pair(std::path::Path::new(&info.adb_path), &addr, &code)
}

#[tauri::command]
fn wifi_connect(
    addr: String,
    settings: State<'_, Arc<SettingsState>>,
    session: State<'_, Arc<SessionManager>>,
) -> Result<String, String> {
    let info = session
        .folder_info()
        .ok_or_else(|| "adb folder not set".to_string())?;
    let trimmed = addr.trim().to_string();
    let msg = adb_connect(std::path::Path::new(&info.adb_path), &trimmed)?;
    let _ = settings.update_and_save(|s| {
        s.last_wifi_addr = Some(trimmed.clone());
        s.preferred_serial = Some(trimmed);
    });
    session.set_preferred_serial(Some(addr.trim().to_string()));
    Ok(msg)
}

#[tauri::command]
fn update_look_settings(
    look: LookSettings,
    app: AppHandle,
    settings: State<'_, Arc<SettingsState>>,
) -> Result<LookSettings, String> {
    let mut clean = look;
    clean.sanitize();
    settings.update_and_save(|s| {
        s.look = clean.clone();
    })?;
    let _ = app.emit("look_settings_changed", clean.clone());
    Ok(clean)
}

#[tauri::command]
fn update_ui_settings(
    ui: UiSettings,
    app: AppHandle,
    settings: State<'_, Arc<SettingsState>>,
) -> Result<UiSettings, String> {
    settings.update_and_save(|s| {
        s.ui = ui.clone();
    })?;
    let _ = app.emit("ui_settings_changed", ui.clone());
    Ok(ui)
}

#[tauri::command]
fn scroll_button(
    direction: f32,
    axis: Option<String>,
    panic: State<'_, Arc<PanicState>>,
    settings: State<'_, Arc<SettingsState>>,
    session: State<'_, Arc<SessionManager>>,
) -> Result<(), String> {
    if panic.is_frozen() {
        return Ok(());
    }
    let sc = settings.snapshot().scroll;
    let delta = button_scroll_amount(&sc.button_step, sc.speed_percent, sc.reverse, direction);
    if axis.as_deref() == Some("x") {
        session.send_scroll(delta, 0.0)
    } else {
        session.send_scroll(0.0, delta)
    }
}

#[tauri::command]
fn scroll_analog(
    delta: f32,
    axis: Option<String>,
    panic: State<'_, Arc<PanicState>>,
    settings: State<'_, Arc<SettingsState>>,
    session: State<'_, Arc<SessionManager>>,
) -> Result<(), String> {
    if panic.is_frozen() {
        return Ok(());
    }
    let sc = settings.snapshot().scroll;
    let v = analog_scroll_amount(delta, sc.speed_percent, sc.reverse);
    if axis.as_deref() == Some("x") {
        session.send_scroll(v, 0.0)
    } else {
        session.send_scroll(0.0, v)
    }
}

#[tauri::command]
fn touch_event(
    action: u8,
    norm_x: f32,
    norm_y: f32,
    panic: State<'_, Arc<PanicState>>,
    overlay: State<'_, Arc<OverlayState>>,
    session: State<'_, Arc<SessionManager>>,
) -> Result<(), String> {
    if panic.is_frozen()
        || !overlay
            .phone_control
            .load(std::sync::atomic::Ordering::SeqCst)
    {
        return Ok(());
    }
    session.send_touch(action, norm_x, norm_y)
}

#[tauri::command]
fn toggle_click_through(app: AppHandle, overlay: State<'_, Arc<OverlayState>>) -> (bool, bool) {
    let (disabled, phone_ctrl) = overlay.toggle_click_through_disabled();
    let _ = app.emit(
        "interaction_mode_changed",
        serde_json::json!({ "clickThroughDisabled": disabled, "phoneControl": phone_ctrl }),
    );
    (disabled, phone_ctrl)
}

#[tauri::command]
fn hide_settings(app: AppHandle) {
    hide_settings_window(&app);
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

fn trigger_panic(app: &AppHandle) {
    hide_settings_window(app);
    app.state::<Arc<OverlayState>>().clear_interaction_modes();
    let _ = app.emit(
        "interaction_mode_changed",
        serde_json::json!({ "clickThroughDisabled": false, "phoneControl": false }),
    );
    let panic = app.state::<Arc<PanicState>>();
    let epoch = panic.trigger();
    // 1. Hide immediately — never wait for network or phone.
    if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
        let _ = w.hide();
    }
    // 2. Tell webview to clear canvas, close decoder, and drop queued video.
    let _ = app.emit("panic_clear", epoch);
    // 3. Disconnect on a background thread.
    let session = Arc::clone(&app.state::<Arc<SessionManager>>());
    std::thread::spawn(move || {
        session.stop();
    });
    tracing::info!(
        action = "panic",
        "panic triggered; overlay hidden and disconnecting"
    );
}

fn toggle_show_hide(app: &AppHandle) {
    let panic = app.state::<Arc<PanicState>>();
    let overlay_state = app.state::<Arc<OverlayState>>();
    if panic.is_visible() {
        panic.set_visible(false);
        if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
            let _ = w.hide();
        }
    } else {
        let was_panicked = panic.is_panicked();
        panic.clear_panic_on_show();
        if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
            apply_flags(&w, overlay_state.inner());
            let _ = w.show();
        }
        if was_panicked {
            let _ = app.emit("reconnect_after_panic", true);
        }
    }
}

fn do_scroll_hotkey(app: &AppHandle, direction: f32) {
    let panic = app.state::<Arc<PanicState>>();
    if panic.is_frozen() {
        return;
    }
    let settings = app.state::<Arc<SettingsState>>();
    let sc = settings.snapshot().scroll;
    let delta = button_scroll_amount(&sc.button_step, sc.speed_percent, sc.reverse, direction);
    let session = app.state::<Arc<SessionManager>>();
    if let Err(err) = session.send_scroll(0.0, delta) {
        let _ = app.emit("scroll_error", err);
    }
}

fn dispatch_hotkey(app: &AppHandle, action: HotkeyAction) {
    match action {
        HotkeyAction::ShowHide => toggle_show_hide(app),
        HotkeyAction::Panic => trigger_panic(app),
        HotkeyAction::Freeze => {
            let panic = app.state::<Arc<PanicState>>();
            let frozen = panic.toggle_freeze();
            let _ = app.emit("freeze_changed", frozen);
        }
        HotkeyAction::ToggleClickThrough => {
            let overlay = app.state::<Arc<OverlayState>>();
            let (disabled, phone_ctrl) = overlay.toggle_click_through_disabled();
            let _ = app.emit(
                "interaction_mode_changed",
                serde_json::json!({ "clickThroughDisabled": disabled, "phoneControl": phone_ctrl }),
            );
        }
        HotkeyAction::TogglePhoneControl => {
            let overlay = app.state::<Arc<OverlayState>>();
            let (disabled, phone_ctrl) = overlay.toggle_phone_control();
            let _ = app.emit(
                "interaction_mode_changed",
                serde_json::json!({ "clickThroughDisabled": disabled, "phoneControl": phone_ctrl }),
            );
        }
        HotkeyAction::Bigger => {
            if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
                let settings = app.state::<Arc<SettingsState>>();
                scale_card(&w, settings.inner(), RESIZE_STEP_PX);
            }
        }
        HotkeyAction::Smaller => {
            if let Some(w) = app.get_webview_window(OVERLAY_LABEL) {
                let settings = app.state::<Arc<SettingsState>>();
                scale_card(&w, settings.inner(), -RESIZE_STEP_PX);
            }
        }
        HotkeyAction::ScrollUp => do_scroll_hotkey(app, 1.0),
        HotkeyAction::ScrollDown => do_scroll_hotkey(app, -1.0),
        HotkeyAction::Settings => toggle_settings_window(app),
        HotkeyAction::QualityToggle => {
            let settings = app.state::<Arc<SettingsState>>();
            let session = app.state::<Arc<SessionManager>>();
            let cur = settings.snapshot().quality;
            let next_mode = if cur.mode == "fast" { "clear" } else { "fast" };
            let next = QualitySettings {
                mode: next_mode.to_string(),
                ..cur
            };
            let _ = settings.update_and_save(|s| {
                s.quality = next.clone();
            });
            session.set_quality(next.clone());
            session.force_reconnect();
            let _ = app.emit("quality_settings_changed", next);
        }
        HotkeyAction::LookToggle => {
            let settings = app.state::<Arc<SettingsState>>();
            let cur = settings.snapshot().look;
            let next_mode = if cur.mode == "solid" {
                "seethrough"
            } else {
                "solid"
            };
            let next = LookSettings {
                mode: next_mode.to_string(),
                ..cur
            };
            let _ = settings.update_and_save(|s| {
                s.look = next.clone();
            });
            let _ = app.emit("look_settings_changed", next);
        }
        HotkeyAction::Quit => {
            let session = app.state::<Arc<SessionManager>>();
            session.stop();
            app.exit(0);
        }
    }
}

fn main() {
    let ring = Arc::new(LogRing::default());
    let base_dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("sally");
    let log_dir = base_dir.join("logs");
    let settings_path = base_dir.join("sally-settings.json");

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

    let settings = Arc::new(SettingsState::load(settings_path));
    let overlay_state = Arc::new(OverlayState::default());
    let session = Arc::new(SessionManager::default());
    let panic_state = Arc::new(PanicState::new_visible());
    let hk_state = Arc::new(HotkeyState::default());

    *hk_state.bindings.lock().unwrap_or_else(|e| e.into_inner()) = settings.snapshot().hotkey_map();

    let ov_setup = Arc::clone(&overlay_state);
    let ses_setup = Arc::clone(&session);
    let ses_exit = Arc::clone(&session);
    let set_setup = Arc::clone(&settings);

    tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if let Some((action, pressed_at)) =
                        hotkeys::lookup_action(app, shortcut, &event)
                    {
                        dispatch_hotkey(app, action);
                        let ms = pressed_at.elapsed().as_secs_f64() * 1000.0;
                        tracing::info!(action = action.id(), ms, "hotkey handled");
                    }
                })
                .build(),
        )
        .manage(ring)
        .manage(settings)
        .manage(overlay_state)
        .manage(session)
        .manage(panic_state)
        .manage(hk_state)
        .invoke_handler(tauri::generate_handler![
            set_interactive_rects,
            get_diag,
            get_status,
            get_logs,
            get_failed_hotkeys,
            run_checks,
            set_scrcpy_folder,
            select_device,
            report_decoder_unsupported,
            resize_card,
            step_card_size,
            toggle_freeze,
            hide_overlay,
            toggle_settings,
            hide_settings,
            get_settings,
            update_scroll_settings,
            update_quality_settings,
            update_look_settings,
            wifi_pair,
            wifi_connect,
            update_ui_settings,
            scroll_button,
            scroll_analog,
            touch_event,
            toggle_click_through,
            start_stream,
            stop_stream,
            close_app
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            ses_setup.attach_app(handle.clone());
            let snap = set_setup.snapshot();
            if let Some(folder) = snap.scrcpy_folder {
                let _ = ses_setup.set_scrcpy_folder(std::path::Path::new(&folder));
            }
            if let Some(serial) = snap.preferred_serial {
                ses_setup.set_preferred_serial(Some(serial));
            }
            ses_setup.set_quality(snap.quality);

            let window = app
                .get_webview_window(OVERLAY_LABEL)
                .expect("overlay window missing");
            apply_flags(&window, &ov_setup);
            restore_geometry(&window, &set_setup);
            hotkeys::register_all(&handle);
            spawn_hit_test(
                handle,
                window,
                Arc::clone(&ov_setup),
                Arc::clone(&ses_setup),
                Arc::clone(&set_setup),
            );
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
