//! adb folder validation, pinned scrcpy-server v5.2 SHA-256 check, and device listing.

use crate::status::{msg, DeviceChoice};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Pinned official Genymobile scrcpy release (spec section 2).
pub const PINNED_SCRCPY_VERSION: &str = "5.2";
pub const PINNED_SERVER_SHA256: &str =
    "24c077cb675b72adfa759e9d46a561585201a999fba172e196de85c71aae7e56";

/// Result of checking a user-chosen scrcpy folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrcpyFolderInfo {
    pub folder: String,
    pub adb_path: String,
    pub server_path: String,
    pub adb_version: String,
    pub server_sha256: String,
}

/// Computes the lowercase hex SHA-256 of a file.
pub fn file_sha256(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

/// Verifies `scrcpy-server` hash against the pinned v5.2 hash.
pub fn check_server_hash(server_path: &Path, expected_sha256: &str) -> Result<String, String> {
    let actual = file_sha256(server_path)?;
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        return Err(msg::SERVER_VERSION_MISMATCH.to_string());
    }
    Ok(actual)
}

/// Checks that `folder` contains `adb.exe` and the pinned `scrcpy-server` (v5.2).
pub fn validate_scrcpy_folder(folder: &Path) -> Result<ScrcpyFolderInfo, String> {
    if !folder.exists() || !folder.is_dir() {
        return Err(msg::ADB_FOLDER_NOT_SET.to_string());
    }
    let adb_path = folder.join("adb.exe");
    let server_path = folder.join("scrcpy-server");
    if !adb_path.is_file() {
        return Err("adb.exe not found in that folder".to_string());
    }
    if !server_path.is_file() {
        return Err("scrcpy-server not found in that folder".to_string());
    }
    let server_sha256 = check_server_hash(&server_path, PINNED_SERVER_SHA256)?;
    let adb_version = read_adb_version(&adb_path)?;
    Ok(ScrcpyFolderInfo {
        folder: folder.to_string_lossy().to_string(),
        adb_path: adb_path.to_string_lossy().to_string(),
        server_path: server_path.to_string_lossy().to_string(),
        adb_version,
        server_sha256,
    })
}

pub fn run_adb(adb_path: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(adb_path);
    cmd.args(args);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd
        .output()
        .map_err(|e| format!("failed to run adb.exe: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let err = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!("adb {} failed: {err}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn read_adb_version(adb_path: &Path) -> Result<String, String> {
    let raw = run_adb(adb_path, &["version"])?;
    let first = raw.lines().next().unwrap_or("unknown").trim();
    Ok(first.to_string())
}

/// Pairs an Android 11+ phone using wireless debugging (`adb pair`).
/// Never logs the pairing code.
pub fn adb_pair(adb_path: &Path, addr: &str, code: &str) -> Result<String, String> {
    let a = addr.trim();
    let c = code.trim();
    if a.is_empty() || c.is_empty() {
        return Err("Enter both pairing address and code.".to_string());
    }
    let out = run_adb(adb_path, &["pair", a, c]).map_err(|_| {
        "Wi-Fi address unreachable. Check the code/address, hotspot isolation, or use USB."
            .to_string()
    })?;
    if out.to_ascii_lowercase().contains("failed") {
        return Err("Pairing failed. Check the address and 6-digit code.".to_string());
    }
    Ok("Paired successfully. Now enter the Connect address.".to_string())
}

/// Connects to an Android 11+ phone over Wi-Fi (`adb connect`).
pub fn adb_connect(adb_path: &Path, addr: &str) -> Result<String, String> {
    let a = addr.trim();
    if a.is_empty() {
        return Err("Enter the new Wi-Fi connect address.".to_string());
    }
    let out = run_adb(adb_path, &["connect", a])
        .map_err(|_| "Wi-Fi address unreachable. Enter the new address or use USB.".to_string())?;
    let lower = out.to_ascii_lowercase();
    if lower.contains("failed") || lower.contains("cannot connect") || lower.contains("unable") {
        return Err(
            "Wi-Fi address unreachable. If the port changed, enter the new address — some hotspots block peer devices (use USB)."
                .to_string(),
        );
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceSelection {
    Ready { serial: String, label: String },
    Unauthorized,
    NoneFound,
    Multiple(Vec<DeviceChoice>),
}

/// Parses `adb devices -l` output into a clear single-device / error / chooser result.
pub fn parse_adb_devices(output: &str, preferred_serial: Option<&str>) -> DeviceSelection {
    let mut ready = Vec::<DeviceChoice>::new();
    let mut unauthorized = 0usize;

    for line in output.lines().skip(1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        match state {
            "device" => {
                let model = trimmed
                    .split_whitespace()
                    .find_map(|tok| tok.strip_prefix("model:"))
                    .unwrap_or(serial);
                ready.push(DeviceChoice {
                    serial: serial.to_string(),
                    label: format!("{model} ({serial})"),
                });
            }
            "unauthorized" => unauthorized += 1,
            _ => {}
        }
    }

    if let Some(pref) = preferred_serial {
        if let Some(found) = ready.iter().find(|d| d.serial == pref) {
            return DeviceSelection::Ready {
                serial: found.serial.clone(),
                label: found.label.clone(),
            };
        }
    }

    match ready.len() {
        1 => DeviceSelection::Ready {
            serial: ready[0].serial.clone(),
            label: ready[0].label.clone(),
        },
        n if n > 1 => DeviceSelection::Multiple(ready),
        _ if unauthorized > 0 => DeviceSelection::Unauthorized,
        _ => DeviceSelection::NoneFound,
    }
}

/// Tiny folder picker using Windows Forms (zero extra crate downloads).
#[cfg(windows)]
pub fn pick_scrcpy_folder() -> Option<PathBuf> {
    let script = "Add-Type -AssemblyName System.Windows.Forms; \
        $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
        $d.Description = 'Select the extracted scrcpy v5.2 folder (containing adb.exe and scrcpy-server)'; \
        if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { Write-Output $d.SelectedPath }";
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-STA", "-Command", script]);
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().ok()?;
    let selected = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if selected.is_empty() {
        None
    } else {
        Some(PathBuf::from(selected))
    }
}

#[cfg(not(windows))]
pub fn pick_scrcpy_folder() -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_no_device_unauthorized_single_and_multiple() {
        let none = "List of devices attached\n\n";
        assert_eq!(parse_adb_devices(none, None), DeviceSelection::NoneFound);

        let unauth = "List of devices attached\nABC123\tunauthorized\n";
        assert_eq!(
            parse_adb_devices(unauth, None),
            DeviceSelection::Unauthorized
        );

        let single =
            "List of devices attached\nV2502i\tdevice product:V2502 model:V2502 device:V2502\n";
        assert_eq!(
            parse_adb_devices(single, None),
            DeviceSelection::Ready {
                serial: "V2502i".to_string(),
                label: "V2502 (V2502i)".to_string(),
            }
        );

        let multi =
            "List of devices attached\nDEV1\tdevice model:PhoneA\nDEV2\tdevice model:PhoneB\n";
        assert!(matches!(
            parse_adb_devices(multi, None),
            DeviceSelection::Multiple(v) if v.len() == 2
        ));
        assert_eq!(
            parse_adb_devices(multi, Some("DEV2")),
            DeviceSelection::Ready {
                serial: "DEV2".to_string(),
                label: "PhoneB (DEV2)".to_string(),
            }
        );
    }

    #[test]
    fn server_hash_mismatch_returns_spec_message() {
        let dir = std::env::temp_dir().join(format!("sally-adb-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let p = dir.join("scrcpy-server");
        fs::write(&p, b"wrong server version").unwrap();
        assert_eq!(
            check_server_hash(&p, PINNED_SERVER_SHA256).unwrap_err(),
            msg::SERVER_VERSION_MISMATCH
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
