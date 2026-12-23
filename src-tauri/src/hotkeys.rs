//! Global hotkeys for sally (spec section 9), adapted from tally's `hotkeys.rs`.
//! Includes `=` -> `Equal` and `-` -> `Minus` normalization missing in tally.

use std::collections::{BTreeMap, HashMap};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};

pub const TAKEN_BY_OTHER_APP: &str = "Taken by another app, pick a different combo";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HotkeyAction {
    ShowHide,
    Panic,
    Freeze,
    QualityToggle,
    LookToggle,
    ScrollUp,
    ScrollDown,
    ToggleClickThrough,
    TogglePhoneControl,
    Bigger,
    Smaller,
    Settings,
    Quit,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 13] = [
        Self::ShowHide,
        Self::Panic,
        Self::Freeze,
        Self::QualityToggle,
        Self::LookToggle,
        Self::ScrollUp,
        Self::ScrollDown,
        Self::ToggleClickThrough,
        Self::TogglePhoneControl,
        Self::Bigger,
        Self::Smaller,
        Self::Settings,
        Self::Quit,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::ShowHide => "showHide",
            Self::Panic => "panic",
            Self::Freeze => "freeze",
            Self::QualityToggle => "qualityToggle",
            Self::LookToggle => "lookToggle",
            Self::ScrollUp => "scrollUp",
            Self::ScrollDown => "scrollDown",
            Self::ToggleClickThrough => "toggleClickThrough",
            Self::TogglePhoneControl => "togglePhoneControl",
            Self::Bigger => "bigger",
            Self::Smaller => "smaller",
            Self::Settings => "settings",
            Self::Quit => "quit",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ShowHide => "Show / hide",
            Self::Panic => "Panic",
            Self::Freeze => "Freeze / unfreeze",
            Self::QualityToggle => "Flip Fast / Clear",
            Self::LookToggle => "See-through / solid",
            Self::ScrollUp => "Scroll up",
            Self::ScrollDown => "Scroll down",
            Self::ToggleClickThrough => "Toggle click-through",
            Self::TogglePhoneControl => "Toggle phone control",
            Self::Bigger => "Bigger",
            Self::Smaller => "Smaller",
            Self::Settings => "Settings",
            Self::Quit => "Quit",
        }
    }

    pub fn default_combo(self) -> &'static str {
        match self {
            Self::ShowHide => "Ctrl+Alt+V",
            Self::Panic => "Ctrl+Alt+B",
            Self::Freeze => "Ctrl+Alt+F",
            Self::QualityToggle => "Ctrl+Alt+G",
            Self::LookToggle => "Ctrl+Alt+T",
            Self::ScrollUp => "Ctrl+Alt+I",
            Self::ScrollDown => "Ctrl+Alt+K",
            Self::ToggleClickThrough => "Ctrl+Shift+D",
            Self::TogglePhoneControl => "Ctrl+Alt+D",
            Self::Bigger => "Ctrl+Alt+=",
            Self::Smaller => "Ctrl+Alt+-",
            Self::Settings => "Ctrl+Alt+.",
            Self::Quit => "Ctrl+Alt+Shift+Q",
        }
    }
}

pub fn default_bindings() -> BTreeMap<HotkeyAction, String> {
    HotkeyAction::ALL
        .into_iter()
        .map(|a| (a, a.default_combo().to_string()))
        .collect()
}

/// Normalizes user-facing combos (including `=`, `-`, `,`, `.`) for `Shortcut::from_str`.
pub fn normalize_combo(combo: &str) -> String {
    combo
        .split('+')
        .map(|part| match part.trim() {
            "," => "Comma".to_string(),
            "." => "Period".to_string(),
            "=" => "Equal".to_string(),
            "-" => "Minus".to_string(),
            "Win" | "Meta" | "Cmd" => "Super".to_string(),
            "Ctrl" => "Control".to_string(),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn is_modifier_token(tok: &str) -> bool {
    matches!(
        tok.to_ascii_lowercase().as_str(),
        "ctrl" | "control" | "alt" | "shift" | "super" | "meta" | "cmd" | "win"
    )
}

pub fn validate_binding(
    action: HotkeyAction,
    combo: &str,
    bindings: &BTreeMap<HotkeyAction, String>,
) -> Result<Shortcut, String> {
    let trimmed = combo.trim();
    if trimmed.is_empty() {
        return Err("Enter a key combination.".to_string());
    }
    let parts: Vec<&str> = trimmed.split('+').map(str::trim).collect();
    let has_mod = parts.iter().any(|p| is_modifier_token(p));
    let has_key = parts.iter().any(|p| !p.is_empty() && !is_modifier_token(p));
    if !has_mod || !has_key {
        return Err("Include at least one modifier (Ctrl, Alt, Shift, or Win).".to_string());
    }
    let normalized = normalize_combo(trimmed);
    let shortcut = Shortcut::from_str(&normalized)
        .map_err(|_| format!("Key combination could not be understood: {trimmed}"))?;
    for (other, other_combo) in bindings {
        if *other != action && normalize_combo(other_combo).eq_ignore_ascii_case(&normalized) {
            return Err(format!("Already used by {}.", other.label()));
        }
    }
    Ok(shortcut)
}

pub struct HotkeyState {
    pub bindings: Mutex<BTreeMap<HotkeyAction, String>>,
    pub shortcut_map: Mutex<HashMap<Shortcut, HotkeyAction>>,
    pub failed: Mutex<Vec<String>>,
}

impl Default for HotkeyState {
    fn default() -> Self {
        Self {
            bindings: Mutex::new(default_bindings()),
            shortcut_map: Mutex::new(HashMap::new()),
            failed: Mutex::new(Vec::new()),
        }
    }
}

/// Registers (or re-registers after laptop sleep/wake) all configured hotkeys.
pub fn register_all(app: &AppHandle) {
    let state = app.state::<Arc<HotkeyState>>();
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();

    let bindings = state
        .bindings
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut map = HashMap::new();
    let mut failed = Vec::new();

    for (action, combo) in bindings {
        let normalized = normalize_combo(&combo);
        let Ok(shortcut) = Shortcut::from_str(&normalized) else {
            failed.push(format!("{} ({combo})", action.label()));
            continue;
        };
        match gs.register(shortcut) {
            Ok(()) => {
                map.insert(shortcut, action);
            }
            Err(e) => {
                tracing::warn!(action = action.id(), error = %e, "hotkey registration failed");
                failed.push(format!("{} ({combo})", action.label()));
            }
        }
    }

    *state.shortcut_map.lock().unwrap_or_else(|e| e.into_inner()) = map;
    *state.failed.lock().unwrap_or_else(|e| e.into_inner()) = failed;
}

pub fn lookup_action(
    app: &AppHandle,
    shortcut: &Shortcut,
    event: &ShortcutEvent,
) -> Option<(HotkeyAction, Instant)> {
    if event.state != ShortcutState::Pressed {
        return None;
    }
    let pressed = Instant::now();
    let state = app.state::<Arc<HotkeyState>>();
    let action = state
        .shortcut_map
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(shortcut)
        .copied()?;
    Some((action, pressed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_sally_defaults_validate_including_equal_minus_period() {
        let bindings = default_bindings();
        assert_eq!(bindings.len(), 13);
        for (action, combo) in &bindings {
            assert!(
                validate_binding(*action, combo, &bindings).is_ok(),
                "default {action:?} = {combo} failed"
            );
        }
    }

    #[test]
    fn rejects_duplicates_and_missing_modifier() {
        let bindings = default_bindings();
        assert!(validate_binding(HotkeyAction::Freeze, "Ctrl+Alt+V", &bindings).is_err());
        assert!(validate_binding(HotkeyAction::Freeze, "F", &bindings).is_err());
        assert!(validate_binding(HotkeyAction::Freeze, "Ctrl+Alt+F", &bindings).is_ok());
    }

    #[test]
    fn normalize_maps_equal_minus_and_period() {
        assert_eq!(normalize_combo("Ctrl+Alt+="), "Control+Alt+Equal");
        assert_eq!(normalize_combo("Ctrl+Alt+-"), "Control+Alt+Minus");
        assert_eq!(normalize_combo("Ctrl+Alt+."), "Control+Alt+Period");
    }
}
