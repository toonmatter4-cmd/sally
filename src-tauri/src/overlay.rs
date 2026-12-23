//! Overlay window: capture protection (`WDA_EXCLUDEFROMCAPTURE`), non-focus mode,
//! supervised click-through hit-test loop, and sleep/wake recovery (adapted from tally).

use crate::hit_test::{decide_interactive, Rect};
use crate::session::{detect_sleep_wake, SessionManager};
use serde::Serialize;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{Emitter, PhysicalPosition, WebviewWindow};

const TICK: Duration = Duration::from_millis(25);
const DIAG_EVERY: Duration = Duration::from_millis(400);
const MARGIN_PX: i32 = 24;
const AFFINITY_EXCLUDE_FROM_CAPTURE: u32 = 17;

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
    pub error: String,
}

#[derive(Default)]
pub struct OverlayState {
    pub rects: Mutex<Vec<Rect>>,
    pub diag: Mutex<OverlayDiag>,
}

/// Applies non-focus, skip-taskbar, always-on-top, and capture exclusion flags.
/// Reads back the real Windows display affinity and NEVER claims hidden if affinity != 17.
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

pub fn place_top_right(window: &WebviewWindow) {
    let Ok(Some(monitor)) = window.primary_monitor() else {
        return;
    };
    let Ok(size) = window.outer_size() else {
        return;
    };
    let area = monitor.size();
    let origin = monitor.position();
    let width = i32::try_from(area.width).unwrap_or(i32::MAX);
    let own = i32::try_from(size.width).unwrap_or(0);
    let x = origin.x + width - own - MARGIN_PX;
    let y = origin.y + MARGIN_PX;
    let _ = window.set_position(PhysicalPosition::new(x, y));
}

pub fn spawn_hit_test(
    window: WebviewWindow,
    state: Arc<OverlayState>,
    session: Arc<SessionManager>,
) {
    let _ = thread::Builder::new()
        .name("sally-hit-test".to_string())
        .spawn(move || loop {
            let _ = catch_unwind(AssertUnwindSafe(|| hit_loop(&window, &state, &session)));
            let _ = window.set_ignore_cursor_events(false);
            win32::reapply_tool_window(&window);
            lock(&state.diag).hit_running = false;
            lock(&state.diag).ignoring = false;
            tracing::error!("hit-test loop stopped unexpectedly; restarting");
            thread::sleep(Duration::from_millis(500));
        });
}

fn hit_loop(window: &WebviewWindow, state: &OverlayState, session: &SessionManager) {
    let mut interactive = true;
    let mut last_emit = Instant::now();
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
                "system wake detected; resetting overlay and stream"
            );
            let _ = window.set_ignore_cursor_events(false);
            interactive = true;
            apply_flags(window, state);
            session.force_reconnect();
        }
        prev_wall = cur_wall;
        prev_mono = cur_mono;

        let res = (|| -> Result<bool, String> {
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
    pub fn read_style(_: &WebviewWindow) -> Result<StyleReport, String> {
        Err("Windows only".to_string())
    }
}
