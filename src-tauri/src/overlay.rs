//! Overlay window: capture protection (`WDA_EXCLUDEFROMCAPTURE`), non-focus mode,
//! supervised click-through hit-test loop, aspect-ratio resize, saved geometry,
//! and sleep/wake recovery including hotkey re-registration.

use crate::hit_test::{decide_interactive, Rect};
use crate::hotkeys;
use crate::session::{detect_sleep_wake, SessionManager};
use crate::settings_store::{default_card_size, SettingsState, MAX_WINDOW_H, MIN_WINDOW_H};
use serde::Serialize;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewWindow};

const TICK: Duration = Duration::from_millis(25);
const DIAG_EVERY: Duration = Duration::from_millis(400);
const SAVE_DEBOUNCE: Duration = Duration::from_millis(800);
const MARGIN_PX: i32 = 24;
const AFFINITY_EXCLUDE_FROM_CAPTURE: u32 = 17;
const DEFAULT_PHONE_ASPECT: f64 = 1260.0 / 2800.0;
const CHROME_H: u32 = 58;
const CHROME_W: u32 = 16;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() * 1000 + u64::from(d.subsec_millis()))
        .unwrap_or(0)
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayDiag {
    pub protected: bool,
    pub affinity: u32,
    pub no_activate: bool,
    pub tool_window: bool,
    pub hit_running: bool,
    pub ignoring: bool,
    pub click_through_disabled: bool,
    pub phone_control: bool,
    pub error: String,
}

#[derive(Default)]
pub struct OverlayState {
    pub rects: Mutex<Vec<Rect>>,
    pub diag: Mutex<OverlayDiag>,
    pub click_through_disabled: std::sync::atomic::AtomicBool,
    pub phone_control: std::sync::atomic::AtomicBool,
}

impl OverlayState {
    pub fn toggle_click_through_disabled(&self) -> (bool, bool) {
        use std::sync::atomic::Ordering;
        let next = !self.click_through_disabled.load(Ordering::SeqCst);
        self.click_through_disabled.store(next, Ordering::SeqCst);
        let pc = if !next {
            self.phone_control.store(false, Ordering::SeqCst);
            false
        } else {
            self.phone_control.load(Ordering::SeqCst)
        };
        let mut d = lock(&self.diag);
        d.click_through_disabled = next;
        d.phone_control = pc;
        (next, pc)
    }

    pub fn toggle_phone_control(&self) -> (bool, bool) {
        use std::sync::atomic::Ordering;
        let next = !self.phone_control.load(Ordering::SeqCst);
        self.phone_control.store(next, Ordering::SeqCst);
        self.click_through_disabled.store(next, Ordering::SeqCst);
        let mut d = lock(&self.diag);
        d.phone_control = next;
        d.click_through_disabled = next;
        (next, next)
    }

    pub fn clear_interaction_modes(&self) {
        use std::sync::atomic::Ordering;
        self.phone_control.store(false, Ordering::SeqCst);
        self.click_through_disabled.store(false, Ordering::SeqCst);
        let mut d = lock(&self.diag);
        d.phone_control = false;
        d.click_through_disabled = false;
    }

    pub fn is_click_through_disabled(&self) -> bool {
        self.click_through_disabled
            .load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Applies non-focus, skip-taskbar, always-on-top, and capture exclusion flags.
/// Reads back real Windows display affinity and NEVER claims hidden if affinity != 17.
pub fn apply_flags(window: &WebviewWindow, state: &OverlayState) {
    let mut errors = Vec::new();
    let mut note = |what: &str, r: tauri::Result<()>| {
        if let Err(e) = r {
            errors.push(format!("{what}: {e}"));
        }
    };
    note("content protection", window.set_content_protected(true));
    note("non-focusable", window.set_focusable(false));
    note("skip taskbar", window.set_skip_taskbar(true));
    note("always on top", window.set_always_on_top(true));
    note("accept mouse", window.set_ignore_cursor_events(false));
    win32::harden(window, &mut errors);

    lock(&state.diag).error = errors.join("; ");
    refresh_diag(window, state);

    let d = lock(&state.diag).clone();
    if !d.protected {
        tracing::error!(affinity = d.affinity, error = %d.error, "capture protection failed");
    }
}

pub fn refresh_diag(window: &WebviewWindow, state: &OverlayState) {
    let style = win32::read_style(window);
    let mut d = lock(&state.diag);
    match style {
        Ok(s) => {
            d.affinity = s.affinity;
            d.protected = s.affinity == AFFINITY_EXCLUDE_FROM_CAPTURE;
            d.no_activate = s.no_activate;
            d.tool_window = s.tool_window;
        }
        Err(e) => {
            d.protected = false;
            d.affinity = 0;
            if d.error.is_empty() {
                d.error = e;
            }
        }
    }
}

/// Restores saved position & size if available, or picks ~85% usable height top-right.
pub fn restore_geometry(window: &WebviewWindow, settings: &SettingsState) {
    let snap = settings.snapshot();
    let (work_w, work_h, origin_x, origin_y) = window
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| {
            let wa = m.work_area();
            (wa.size.width, wa.size.height, wa.position.x, wa.position.y)
        })
        .unwrap_or((1366, 728, 0, 0));

    let (def_w, def_h) = default_card_size(work_w, work_h, DEFAULT_PHONE_ASPECT);
    let w = snap.window.width.unwrap_or(def_w);
    let h = snap.window.height.unwrap_or(def_h);
    let _ = window.set_size(LogicalSize::new(f64::from(w), f64::from(h)));

    let x = snap
        .window
        .x
        .unwrap_or_else(|| origin_x + i32::try_from(work_w).unwrap_or(1366) - w as i32 - MARGIN_PX);
    let y = snap.window.y.unwrap_or(origin_y + MARGIN_PX);
    let _ = window.set_position(PhysicalPosition::new(x, y));
}

pub const SETTINGS_LABEL: &str = "settings";

/// Applies capture protection (`WDA_EXCLUDEFROMCAPTURE`) and `WS_EX_TOOLWINDOW` to Settings
/// while keeping it focusable (clears `WS_EX_NOACTIVATE` and `WS_EX_TRANSPARENT`).
pub fn harden_settings_window(window: &WebviewWindow) {
    let _ = window.set_content_protected(true);
    let _ = window.set_focusable(true);
    let _ = window.set_skip_taskbar(true);
    let _ = window.set_ignore_cursor_events(false);
    win32::harden_focusable_tool_window(window);
}

pub fn toggle_settings_window(app: &AppHandle) {
    let Some(w) = app.get_webview_window(SETTINGS_LABEL) else {
        return;
    };
    if w.is_visible().unwrap_or(false) {
        let _ = w.hide();
    } else {
        harden_settings_window(&w);
        let _ = w.show();
        let _ = w.set_focus();
    }
}

pub fn hide_settings_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(SETTINGS_LABEL) {
        let _ = w.hide();
    }
}

/// Scales the card height up or down by `delta_px` while keeping phone aspect ratio.
pub fn scale_card(window: &WebviewWindow, settings: &SettingsState, delta_px: i32) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let cur = window
        .outer_size()
        .map(|s| (f64::from(s.height) / scale).round() as i32)
        .unwrap_or(620);
    let next_h = (cur + delta_px).clamp(MIN_WINDOW_H as i32, MAX_WINDOW_H as i32) as u32;
    set_card_height(window, settings, next_h, DEFAULT_PHONE_ASPECT);
}

/// Resizes the card to `height_px` preserving `aspect` and persists geometry.
pub fn set_card_height(
    window: &WebviewWindow,
    settings: &SettingsState,
    height_px: u32,
    aspect: f64,
) {
    let safe_aspect = if aspect.is_finite() && aspect > 0.25 && aspect < 2.2 {
        aspect
    } else {
        DEFAULT_PHONE_ASPECT
    };
    let h = height_px.clamp(MIN_WINDOW_H, MAX_WINDOW_H);
    let body_h = h.saturating_sub(CHROME_H);
    let w = ((f64::from(body_h) * safe_aspect).round() as u32)
        .saturating_add(CHROME_W)
        .max(180);
    let _ = window.set_size(LogicalSize::new(f64::from(w), f64::from(h)));
    win32::reapply_tool_window(window);
    let _ = settings.update_and_save(|s| {
        s.window.width = Some(w);
        s.window.height = Some(h);
    });
}

pub fn spawn_hit_test(
    app: AppHandle,
    window: WebviewWindow,
    state: Arc<OverlayState>,
    session: Arc<SessionManager>,
    settings: Arc<SettingsState>,
) {
    let _ = thread::Builder::new()
        .name("sally-hit-test".to_string())
        .spawn(move || loop {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                hit_loop(&app, &window, &state, &session, &settings)
            }));
            let _ = window.set_ignore_cursor_events(false);
            win32::reapply_tool_window(&window);
            lock(&state.diag).hit_running = false;
            lock(&state.diag).ignoring = false;
            tracing::error!("hit-test loop stopped unexpectedly; restarting");
            thread::sleep(Duration::from_millis(500));
        });
}

fn hit_loop(
    app: &AppHandle,
    window: &WebviewWindow,
    state: &OverlayState,
    session: &SessionManager,
    settings: &SettingsState,
) {
    let mut interactive = true;
    let mut last_emit = Instant::now();
    let mut last_pos: Option<(i32, i32)> = None;
    let mut pos_dirty_since: Option<Instant> = None;
    let mono_start = Instant::now();
    let mut prev_wall = now_wall_ms();
    let mut prev_mono = 0u64;
    lock(&state.diag).hit_running = true;

    loop {
        let started = Instant::now();

        let cur_wall = now_wall_ms();
        let cur_mono = mono_start.elapsed().as_millis() as u64;
        if detect_sleep_wake(prev_wall, prev_mono, cur_wall, cur_mono) {
            tracing::info!(
                action = "sleep_wake",
                "system wake detected; resetting overlay, hotkeys, and stream"
            );
            let _ = window.set_ignore_cursor_events(false);
            interactive = true;
            apply_flags(window, state);
            hotkeys::register_all(app);
            session.force_reconnect();
        }
        prev_wall = cur_wall;
        prev_mono = cur_mono;

        // Track window position changes and save after debounce (never spam disk while dragging).
        if let Ok(pos) = window.outer_position() {
            let cur = (pos.x, pos.y);
            if last_pos.is_some() && last_pos != Some(cur) {
                pos_dirty_since = Some(Instant::now());
            }
            last_pos = Some(cur);
            if let Some(since) = pos_dirty_since {
                if since.elapsed() >= SAVE_DEBOUNCE && !win32::left_button_down() {
                    pos_dirty_since = None;
                    let _ = settings.update_and_save(|s| {
                        s.window.x = Some(cur.0);
                        s.window.y = Some(cur.1);
                    });
                }
            }
        }

        let res = (|| -> Result<bool, String> {
            if state.is_click_through_disabled() {
                return Ok(true);
            }
            let rects = lock(&state.rects).clone();
            let cursor = window.cursor_position().map_err(|e| e.to_string())?;
            let origin = window.inner_position().map_err(|e| e.to_string())?;
            let rel = (
                cursor.x - f64::from(origin.x),
                cursor.y - f64::from(origin.y),
            );
            Ok(decide_interactive(
                &rects,
                rel,
                win32::left_button_down(),
                interactive,
            ))
        })();

        match res {
            Ok(want) => {
                if want != interactive && window.set_ignore_cursor_events(!want).is_ok() {
                    interactive = want;
                    win32::reapply_tool_window(window);
                }
            }
            Err(_) => {
                if !interactive && window.set_ignore_cursor_events(false).is_ok() {
                    interactive = true;
                    win32::reapply_tool_window(window);
                }
            }
        }
        lock(&state.diag).ignoring = !interactive;

        if last_emit.elapsed() >= DIAG_EVERY {
            last_emit = Instant::now();
            refresh_diag(window, state);
            let snap = lock(&state.diag).clone();
            let _ = window.emit("diag", snap);
        }

        thread::sleep(TICK.saturating_sub(started.elapsed()));
    }
}

#[cfg(windows)]
mod win32 {
    use tauri::WebviewWindow;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, GetWindowLongPtrW, SetWindowDisplayAffinity, SetWindowLongPtrW,
        GWL_EXSTYLE, WDA_EXCLUDEFROMCAPTURE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    pub struct StyleReport {
        pub affinity: u32,
        pub no_activate: bool,
        pub tool_window: bool,
    }

    pub fn left_button_down() -> bool {
        let state = unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON.0)) };
        (state as u16 & 0x8000) != 0
    }

    pub fn harden(window: &WebviewWindow, errors: &mut Vec<String>) {
        let Ok(hwnd) = window.hwnd() else {
            errors.push("could not get window handle".to_string());
            return;
        };
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let wanted = current | WS_EX_TOOLWINDOW.0 as isize | WS_EX_NOACTIVATE.0 as isize;
            if wanted != current {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
            }
            let mut affinity = 0u32;
            if GetWindowDisplayAffinity(hwnd, &mut affinity).is_ok()
                && affinity != WDA_EXCLUDEFROMCAPTURE.0
            {
                if let Err(e) = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) {
                    errors.push(format!("display affinity: {e}"));
                }
            }
        }
    }

    pub fn reapply_tool_window(window: &WebviewWindow) {
        let w = window.clone();
        let _ = window.run_on_main_thread(move || {
            let Ok(hwnd) = w.hwnd() else { return };
            unsafe {
                let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let wanted = current | WS_EX_TOOLWINDOW.0 as isize | WS_EX_NOACTIVATE.0 as isize;
                if wanted != current {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
                }
            }
        });
    }

    pub fn harden_focusable_tool_window(window: &WebviewWindow) {
        let Ok(hwnd) = window.hwnd() else { return };
        use windows::Win32::UI::WindowsAndMessaging::WS_EX_TRANSPARENT;
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let wanted = (current | WS_EX_TOOLWINDOW.0 as isize)
                & !(WS_EX_NOACTIVATE.0 as isize | WS_EX_TRANSPARENT.0 as isize);
            if wanted != current {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
            }
            let mut affinity = 0u32;
            if GetWindowDisplayAffinity(hwnd, &mut affinity).is_ok()
                && affinity != WDA_EXCLUDEFROMCAPTURE.0
            {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
        }
    }

    pub fn read_style(window: &WebviewWindow) -> Result<StyleReport, String> {
        let hwnd = window.hwnd().map_err(|e| e.to_string())?;
        let mut affinity = 0u32;
        let ex_style = unsafe {
            GetWindowDisplayAffinity(hwnd, &mut affinity).map_err(|e| e.to_string())?;
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE)
        };
        Ok(StyleReport {
            affinity,
            no_activate: ex_style & WS_EX_NOACTIVATE.0 as isize != 0,
            tool_window: ex_style & WS_EX_TOOLWINDOW.0 as isize != 0,
        })
    }
}

#[cfg(not(windows))]
mod win32 {
    use tauri::WebviewWindow;
    pub struct StyleReport {
        pub affinity: u32,
        pub no_activate: bool,
        pub tool_window: bool,
    }
    pub fn left_button_down() -> bool {
        false
    }
    pub fn harden(_: &WebviewWindow, _: &mut Vec<String>) {}
    pub fn reapply_tool_window(_: &WebviewWindow) {}
    pub fn harden_focusable_tool_window(_: &WebviewWindow) {}
    pub fn read_style(_: &WebviewWindow) -> Result<StyleReport, String> {
        Err("Windows only".to_string())
    }
}
