//! Non-secret settings persistence (`sally-settings.json`) with atomic write and safe fallback.
//! Adapted from tally's `settings_store.rs`.

use crate::hotkeys::{default_bindings, HotkeyAction};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const MIN_WINDOW_W: u32 = 180;
pub const MAX_WINDOW_W: u32 = 1600;
pub const MIN_WINDOW_H: u32 = 260;
pub const MAX_WINDOW_H: u32 = 2400;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WindowGeometry {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl WindowGeometry {
    pub fn clamp(&mut self) {
        self.width = self.width.map(|w| w.clamp(MIN_WINDOW_W, MAX_WINDOW_W));
        self.height = self.height.map(|h| h.clamp(MIN_WINDOW_H, MAX_WINDOW_H));
    }
}

pub const MIN_SCROLL_SPEED: u32 = 10;
pub const MAX_SCROLL_SPEED: u32 = 100;
pub const DEFAULT_SCROLL_SPEED: u32 = 40;

/// Quality modes from spec section 6.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QualitySettings {
    /// `"fast"`, `"balanced"`, `"clear"`, or `"custom"`.
    pub mode: String,
    /// Used when `mode == "custom"`: short side in px (`0` = full resolution).
    pub custom_short_side: u32,
    pub custom_fps: u32,
    pub custom_bitrate_mbps: u32,
}

impl Default for QualitySettings {
    fn default() -> Self {
        Self {
            mode: "balanced".to_string(),
            custom_short_side: 1080,
            custom_fps: 45,
            custom_bitrate_mbps: 8,
        }
    }
}

impl QualitySettings {
    pub fn sanitize(&mut self) {
        if !matches!(self.mode.as_str(), "fast" | "balanced" | "clear" | "custom") {
            self.mode = "balanced".to_string();
        }
        if self.custom_short_side != 0 {
            self.custom_short_side = self.custom_short_side.clamp(360, 2160);
        }
        self.custom_fps = self.custom_fps.clamp(15, 60);
        self.custom_bitrate_mbps = self.custom_bitrate_mbps.clamp(1, 32);
    }

    /// Returns `(short_side_px, fps, bitrate_bps)`. `short_side_px == 0` means full size.
    pub fn effective_params(&self) -> (u32, u32, u32) {
        match self.mode.as_str() {
            "fast" => (720, 60, 4_000_000),
            "clear" => (0, 30, 16_000_000),
            "custom" => (
                self.custom_short_side,
                self.custom_fps,
                self.custom_bitrate_mbps * 1_000_000,
            ),
            _ => (1080, 45, 8_000_000), // "balanced" default
        }
    }
}

/// Converts a desired short side (e.g. `720`) to scrcpy's `max_size` (long side).
/// `short_side == 0` returns `0` (full resolution).
pub fn compute_max_size(short_side: u32, phone_w: u32, phone_h: u32) -> u32 {
    if short_side == 0 {
        return 0;
    }
    let short = phone_w.min(phone_h);
    let long = phone_w.max(phone_h);
    if short == 0 || long == 0 {
        return short_side * 2;
    }
    let computed = (f64::from(short_side) * f64::from(long) / f64::from(short)).round() as u32;
    // Keep even for H.264 encoder compatibility.
    (computed + 1) & !1
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScrollSettings {
    pub speed_percent: u32,
    pub button_step: String,
    pub side: String,
    pub reverse: bool,
}

impl Default for ScrollSettings {
    fn default() -> Self {
        Self {
            speed_percent: DEFAULT_SCROLL_SPEED,
            button_step: "small".to_string(),
            side: "right".to_string(),
            reverse: false,
        }
    }
}

impl ScrollSettings {
    pub fn sanitize(&mut self) {
        self.speed_percent = self.speed_percent.clamp(MIN_SCROLL_SPEED, MAX_SCROLL_SPEED);
        if !matches!(self.button_step.as_str(), "small" | "medium" | "half") {
            self.button_step = "small".to_string();
        }
        if !matches!(self.side.as_str(), "left" | "right") {
            self.side = "right".to_string();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiSettings {
    pub show_freeze_btn: bool,
    pub show_start_btn: bool,
    pub show_hide_btn: bool,
    pub show_side_bar: bool,
    pub show_bottom_bar: bool,
    pub show_hud: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            show_freeze_btn: true,
            show_start_btn: true,
            show_hide_btn: true,
            show_side_bar: true,
            show_bottom_bar: true,
            show_hud: true,
        }
    }
}

/// Visual presentation settings (spec section 7).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LookSettings {
    /// `"seethrough"` (default) or `"solid"`.
    pub mode: String,
    /// Dark pixel transparency cutoff (`0..=100`, default `18`).
    pub dark_cutoff: u32,
    /// Faint dark backing layer behind see-through text (`0..=90`, default `35`).
    pub backing_percent: u32,
    /// Overall card opacity (`20..=100`, default `100`).
    pub opacity_percent: u32,
    /// Invert mostly-white phone screens automatically (with hysteresis).
    pub auto_flip: bool,
    /// Trim percentages (`0..=45` each edge).
    pub trim_top: u32,
    pub trim_bottom: u32,
    pub trim_left: u32,
    pub trim_right: u32,
}

impl Default for LookSettings {
    fn default() -> Self {
        Self {
            mode: "seethrough".to_string(),
            dark_cutoff: 18,
            backing_percent: 35,
            opacity_percent: 100,
            auto_flip: true,
            trim_top: 0,
            trim_bottom: 0,
            trim_left: 0,
            trim_right: 0,
        }
    }
}

impl LookSettings {
    pub fn sanitize(&mut self) {
        if !matches!(self.mode.as_str(), "seethrough" | "solid") {
            self.mode = "seethrough".to_string();
        }
        self.dark_cutoff = self.dark_cutoff.clamp(0, 100);
        self.backing_percent = self.backing_percent.clamp(0, 90);
        self.opacity_percent = self.opacity_percent.clamp(20, 100);
        self.trim_top = self.trim_top.clamp(0, 45);
        self.trim_bottom = self.trim_bottom.clamp(0, 45);
        self.trim_left = self.trim_left.clamp(0, 45);
        self.trim_right = self.trim_right.clamp(0, 45);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub scrcpy_folder: Option<String>,
    pub preferred_serial: Option<String>,
    pub last_wifi_addr: Option<String>,
    pub window: WindowGeometry,
    pub scroll: ScrollSettings,
    pub quality: QualitySettings,
    pub look: LookSettings,
    pub ui: UiSettings,
    pub hotkeys: BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        let hotkeys = default_bindings()
            .into_iter()
            .map(|(a, c)| (a.id().to_string(), c))
            .collect();
        Self {
            scrcpy_folder: None,
            preferred_serial: None,
            last_wifi_addr: None,
            window: WindowGeometry::default(),
            scroll: ScrollSettings::default(),
            quality: QualitySettings::default(),
            look: LookSettings::default(),
            ui: UiSettings::default(),
            hotkeys,
        }
    }
}

impl Settings {
    pub fn sanitize(&mut self) {
        self.window.clamp();
        self.scroll.sanitize();
        self.quality.sanitize();
        self.look.sanitize();
        self.last_wifi_addr = self
            .last_wifi_addr
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self.scrcpy_folder = self
            .scrcpy_folder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self.preferred_serial = self
            .preferred_serial
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        for action in HotkeyAction::ALL {
            let key = action.id().to_string();
            let needs_default = self
                .hotkeys
                .get(&key)
                .map(|v| v.trim().is_empty())
                .unwrap_or(true);
            if needs_default {
                self.hotkeys.insert(key, action.default_combo().to_string());
            }
        }
    }

    pub fn hotkey_map(&self) -> BTreeMap<HotkeyAction, String> {
        let mut out = default_bindings();
        for (k, v) in &self.hotkeys {
            if let Some(action) = HotkeyAction::from_id(k) {
                if !v.trim().is_empty() {
                    out.insert(action, v.trim().to_string());
                }
            }
        }
        out
    }
}

pub struct SettingsState {
    pub path: PathBuf,
    pub settings: Mutex<Settings>,
}

impl SettingsState {
    pub fn load(path: PathBuf) -> Self {
        let settings = load_from(&path);
        Self {
            path,
            settings: Mutex::new(settings),
        }
    }

    pub fn snapshot(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn update_and_save<F: FnOnce(&mut Settings)>(&self, f: F) -> Result<(), String> {
        let saved = {
            let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut s);
            s.sanitize();
            s.clone()
        };
        save_to(&self.path, &saved)
    }
}

/// Loads settings from `path`, falling back safely to defaults on missing or invalid JSON.
pub fn load_from(path: &Path) -> Settings {
    let raw = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(_) => return Settings::default(),
    };
    match serde_json::from_str::<Settings>(&raw) {
        Ok(mut s) => {
            s.sanitize();
            s
        }
        Err(e) => {
            tracing::warn!(error = %e, "sally-settings.json invalid; using defaults");
            Settings::default()
        }
    }
}

/// Atomically writes `settings` to `path` via a sibling `.tmp` file and rename.
pub fn save_to(path: &Path, settings: &Settings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create settings dir: {e}"))?;
    }
    let json =
        serde_json::to_string_pretty(settings).map_err(|e| format!("serialize settings: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("write temp settings: {e}"))?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(path);
        if let Err(e2) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("replace settings file: {e} / {e2}"));
        }
    }
    Ok(())
}

/// Computes a default phone-shaped card size (~85% of usable monitor height).
pub fn default_card_size(work_w: u32, work_h: u32, phone_aspect: f64) -> (u32, u32) {
    let aspect = if phone_aspect.is_finite() && phone_aspect > 0.2 && phone_aspect < 1.5 {
        phone_aspect
    } else {
        1260.0 / 2800.0
    };
    let max_h = (f64::from(work_h) * 0.85).round() as u32;
    let h = max_h.clamp(MIN_WINDOW_H, work_h.max(MIN_WINDOW_H));
    let body_h = h.saturating_sub(56);
    let w = (f64::from(body_h) * aspect + 16.0).round() as u32;
    let w = w.clamp(MIN_WINDOW_W, work_w.max(MIN_WINDOW_W));
    (w, h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir()
            .join(format!("sally-settings-test-{nanos}"))
            .join(name)
    }

    #[test]
    fn round_trip_save_and_load() {
        let path = temp_path("settings.json");
        let s = Settings {
            scrcpy_folder: Some(r"D:\dev\tools\scrcpy-v5.2".to_string()),
            window: WindowGeometry {
                x: Some(900),
                y: Some(24),
                width: Some(300),
                height: Some(620),
            },
            ..Default::default()
        };
        save_to(&path, &s).unwrap();
        let loaded = load_from(&path);
        assert_eq!(loaded, s);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupt_settings_fall_back_and_sanitize_clamps() {
        let path = temp_path("bad.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{ invalid").unwrap();
        assert_eq!(load_from(&path), Settings::default());

        let mut s = Settings::default();
        s.window.width = Some(10);
        s.window.height = Some(99999);
        s.hotkeys.remove("panic");
        s.sanitize();
        assert_eq!(s.window.width, Some(MIN_WINDOW_W));
        assert_eq!(s.window.height, Some(MAX_WINDOW_H));
        assert_eq!(s.hotkeys["panic"], HotkeyAction::Panic.default_combo());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn default_card_size_fits_1366x768() {
        let (w, h) = default_card_size(1366, 728, 1260.0 / 2800.0);
        assert!(h <= 630);
        assert!(h >= 600);
        assert!((MIN_WINDOW_W..=340).contains(&w));
    }

    #[test]
    fn compute_max_size_handles_2800x1260_and_clear() {
        assert_eq!(compute_max_size(720, 1260, 2800), 1600);
        assert_eq!(compute_max_size(720, 2800, 1260), 1600);
        assert_eq!(compute_max_size(0, 1260, 2800), 0);
        assert_eq!(compute_max_size(1080, 1080, 2392), 2392);
    }
}
