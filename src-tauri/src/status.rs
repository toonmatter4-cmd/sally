//! Rust-owned UI status model (spec sections 4 & 8).

use serde::{Deserialize, Serialize};

/// High-level dot color & connection state shown on the card pill.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionState {
    Idle,
    Connecting,
    Live,
    Reconnecting,
    Disconnected,
}

/// Exact one-line user messages from spec section 8.
pub mod msg {
    pub const ADB_FOLDER_NOT_SET: &str = "adb folder not set";
    pub const NO_PHONE_FOUND: &str = "no phone found";
    pub const TAP_ALLOW: &str = "tap Allow on the phone";
    pub const SEVERAL_PHONES: &str = "several phones, choose one";
    pub const SERVER_VERSION_MISMATCH: &str = "server version mismatch";
    pub const DECODER_NOT_SUPPORTED: &str = "decoder not supported";
}

/// Device entry shown when adb lists more than one phone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceChoice {
    pub serial: String,
    pub label: String,
}

/// Snapshot emitted to the overlay window whenever state changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusSnapshot {
    pub state: ConnectionState,
    pub message: String,
    pub device_name: String,
    pub adb_path: String,
    pub adb_version: String,
    pub devices: Vec<DeviceChoice>,
    pub attempt: u32,
}

impl Default for StatusSnapshot {
    fn default() -> Self {
        Self {
            state: ConnectionState::Disconnected,
            message: msg::ADB_FOLDER_NOT_SET.to_string(),
            device_name: String::new(),
            adb_path: String::new(),
            adb_version: String::new(),
            devices: Vec::new(),
            attempt: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_status_warns_adb_folder_not_set() {
        let s = StatusSnapshot::default();
        assert_eq!(s.state, ConnectionState::Disconnected);
        assert_eq!(s.message, "adb folder not set");
    }

    #[test]
    fn status_serializes_camel_case() {
        let s = StatusSnapshot {
            state: ConnectionState::Live,
            message: String::new(),
            device_name: "V2502".to_string(),
            adb_path: r"D:\dev\tools\scrcpy-v5.2\adb.exe".to_string(),
            adb_version: "1.0.41".to_string(),
            devices: vec![],
            attempt: 0,
        };
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["state"], "live");
        assert_eq!(v["deviceName"], "V2502");
        assert_eq!(v["adbVersion"], "1.0.41");
    }
}
