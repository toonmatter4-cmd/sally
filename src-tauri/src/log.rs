//! Structured privacy-safe logging (adapted from tally's `log.rs`).
//! Strict allowlist: screen content, pairing codes, and unknown fields are always dropped.

use serde::Serialize;
use std::collections::VecDeque;
use std::fmt;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::Layer;

pub const MAX_ENTRIES: usize = 2000;
pub const MAX_LOG_FILES: usize = 5;

static ACTIVE_SERIAL: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn active_serial_slot() -> &'static Mutex<Option<String>> {
    ACTIVE_SERIAL.get_or_init(|| Mutex::new(None))
}

/// Records the active device serial so logged errors always redact it wherever it appears.
pub fn set_active_serial(serial: Option<&str>) {
    let cleaned = serial
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    *active_serial_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = cleaned;
}

/// Returns the currently tracked device serial, if any.
pub fn active_serial() -> Option<String> {
    active_serial_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Redacts serials, wireless debugging service names, IPv4 addresses, and file paths
/// using the currently active device serial.
pub fn redact_sensitive(input: &str) -> String {
    let current = active_serial();
    redact_sensitive_with_serial(input, current.as_deref())
}

/// Redacts an explicit `current_serial` (if provided), `-s <serial>`, wireless debugging
/// names (`adb-XXXX._adb-tls-connect._tcp`), IPv4 (with optional `:port`), and Windows
/// (including spaces) or Unix file paths.
pub fn redact_sensitive_with_serial(input: &str, current_serial: Option<&str>) -> String {
    let mut s = input.to_string();
    if let Some(serial) = current_serial.map(str::trim).filter(|v| !v.is_empty()) {
        s = s.replace(serial, "[serial]");
    }
    let s = redact_flag_serial(&s);
    let s = redact_wireless_debug_names(&s);
    let s = redact_paths(&s);
    redact_ipv4(&s)
}

fn redact_flag_serial(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find("-s ") {
        let valid_boundary = pos == 0
            || rest[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_whitespace() || matches!(c, '(' | '"' | '\''));
        if !valid_boundary {
            out.push_str(&rest[..pos + 3]);
            rest = &rest[pos + 3..];
            continue;
        }
        out.push_str(&rest[..pos + 3]);
        let after = &rest[pos + 3..];
        let tok_end = after
            .find(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')' | ']' | '"' | '\''))
            .unwrap_or(after.len());
        let token = &after[..tok_end];
        if !token.is_empty() && token != "[serial]" {
            out.push_str("[serial]");
            rest = &after[tok_end..];
        } else {
            out.push_str(token);
            rest = &after[tok_end..];
        }
    }
    out.push_str(rest);
    out
}

fn redact_wireless_debug_names(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let at_boundary = i == 0 || {
            let prev = input[..i].chars().next_back().unwrap_or(' ');
            !prev.is_ascii_alphanumeric() && prev != '_' && prev != '-'
        };
        if at_boundary && input[i..].starts_with("adb-") {
            let tail = &input[i..];
            let end = tail
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, ',' | ';' | ':' | ')' | ']' | '"' | '\'')
                })
                .unwrap_or(tail.len());
            let token = &tail[..end];
            if token.contains("._adb-tls-") {
                out.push_str("[serial]");
                i += end;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_win_drive_start(input: &str, idx: usize) -> bool {
    let b = input.as_bytes();
    if idx + 3 > b.len() {
        return false;
    }
    let at_boundary = idx == 0 || {
        let prev = input[..idx].chars().next_back().unwrap_or(' ');
        !prev.is_ascii_alphanumeric() && prev != '_'
    };
    at_boundary
        && b[idx].is_ascii_alphabetic()
        && b[idx + 1] == b':'
        && (b[idx + 2] == b'\\' || b[idx + 2] == b'/')
}

fn has_more_win_path_sep(slice: &str) -> bool {
    let bytes = slice.as_bytes();
    for i in 0..bytes.len() {
        let ch = bytes[i];
        if matches!(
            ch,
            b'"' | b'\''
                | b'\r'
                | b'\n'
                | b'<'
                | b'>'
                | b'|'
                | b'*'
                | b'?'
                | b';'
                | b','
                | b')'
                | b']'
                | b'}'
                | b':'
        ) {
            return false;
        }
        if ch.is_ascii_whitespace() {
            let after = &slice[i..];
            let trimmed = after.trim_start();
            if trimmed.starts_with('/') {
                return false;
            }
            if is_win_drive_start(trimmed, 0) {
                return false;
            }
        }
        if ch == b'\\' || ch == b'/' {
            return true;
        }
    }
    false
}

fn redact_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if is_win_drive_start(input, i) {
            let start = i;
            let quote = input[..start]
                .chars()
                .next_back()
                .filter(|c| *c == '"' || *c == '\'');
            i += 3;
            while i < input.len() {
                let ch = input[i..].chars().next().unwrap();
                if let Some(q) = quote {
                    if ch == q || matches!(ch, '\r' | '\n') {
                        break;
                    }
                    i += ch.len_utf8();
                    continue;
                }
                if matches!(
                    ch,
                    '"' | '\''
                        | '\r'
                        | '\n'
                        | '<'
                        | '>'
                        | '|'
                        | '*'
                        | '?'
                        | ';'
                        | ','
                        | ')'
                        | ']'
                        | '}'
                        | ':'
                ) {
                    break;
                }
                if ch.is_whitespace() {
                    if has_more_win_path_sep(&input[i..]) {
                        i += ch.len_utf8();
                        continue;
                    }
                    break;
                }
                i += ch.len_utf8();
            }
            out.push_str("[path]");
            continue;
        }

        let b = input.as_bytes()[i];
        let at_unix_boundary = i == 0 || {
            let prev = input[..i].chars().next_back().unwrap_or(' ');
            prev.is_whitespace() || matches!(prev, '"' | '\'' | '(' | '=' | ',' | ';' | ':')
        };
        if b == b'/' && at_unix_boundary && i + 1 < input.len() {
            let next = input[i + 1..].chars().next().unwrap_or(' ');
            if !next.is_whitespace() && !matches!(next, '"' | '\'' | ')' | ']') {
                let tail = &input[i..];
                let end = tail
                    .find(|c: char| {
                        c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | ',' | ';' | ':')
                    })
                    .unwrap_or(tail.len());
                let token = &tail[..end];
                if token.matches('/').count() >= 2 {
                    out.push_str("[path]");
                    i += end;
                    continue;
                }
            }
        }

        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_ipv4_len(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut pos = 0;
    for part in 0..4 {
        let start = pos;
        let mut val: u32 = 0;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() && pos - start < 3 {
            val = val * 10 + u32::from(bytes[pos] - b'0');
            pos += 1;
        }
        if pos == start || val > 255 {
            return None;
        }
        if pos < bytes.len() && bytes[pos].is_ascii_digit() {
            return None;
        }
        if part < 3 {
            if pos >= bytes.len() || bytes[pos] != b'.' {
                return None;
            }
            pos += 1;
        }
    }
    if pos < bytes.len() && bytes[pos] == b':' {
        let port_start = pos + 1;
        let mut p = port_start;
        while p < bytes.len() && bytes[p].is_ascii_digit() && p - port_start < 5 {
            p += 1;
        }
        if p > port_start && (p == bytes.len() || !bytes[p].is_ascii_digit()) {
            pos = p;
        }
    }
    let valid_end = pos == bytes.len()
        || !bytes[pos].is_ascii_alphanumeric() && bytes[pos] != b'.' && bytes[pos] != b'_';
    if valid_end {
        Some(pos)
    } else {
        None
    }
}

fn redact_ipv4(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let at_boundary = i == 0 || {
            let prev = input[..i].chars().next_back().unwrap_or(' ');
            !prev.is_ascii_alphanumeric() && prev != '.' && prev != '_'
        };
        if at_boundary && input.as_bytes()[i].is_ascii_digit() {
            if let Some(len) = match_ipv4_len(&input[i..]) {
                out.push_str("[ip]");
                i += len;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Strict allowlist of safe structured log fields.
pub fn is_allowed_field(name: &str) -> bool {
    matches!(
        name,
        "action"
            | "state"
            | "attempt"
            | "width"
            | "height"
            | "size"
            | "fps"
            | "affinity"
            | "version"
            | "ms"
            | "error"
            | "count"
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub id: u64,
    pub ts: String,
    pub level: String,
    pub target: String,
    pub message: String,
    pub fields: String,
}

struct RingInner {
    next_id: u64,
    entries: VecDeque<LogEntry>,
}

/// Thread-safe, capped in-memory log ring.
pub struct LogRing {
    inner: Mutex<RingInner>,
    capacity: usize,
}

impl Default for LogRing {
    fn default() -> Self {
        Self::new(MAX_ENTRIES)
    }
}

impl LogRing {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(RingInner {
                next_id: 0,
                entries: VecDeque::with_capacity(capacity.min(MAX_ENTRIES)),
            }),
            capacity: capacity.max(1),
        }
    }

    pub fn push(&self, level: &str, target: &str, message: String, fields: String) -> LogEntry {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.next_id += 1;
        let entry = LogEntry {
            id: inner.next_id,
            ts: format_timestamp(),
            level: level.to_string(),
            target: target.to_string(),
            message,
            fields,
        };
        while inner.entries.len() >= self.capacity {
            inner.entries.pop_front();
        }
        inner.entries.push_back(entry.clone());
        entry
    }

    pub fn entries(&self) -> Vec<LogEntry> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .iter()
            .cloned()
            .collect()
    }
}

struct SafeVisitor {
    message: String,
    fields: Vec<String>,
}

impl SafeVisitor {
    fn new() -> Self {
        Self {
            message: String::new(),
            fields: Vec::new(),
        }
    }

    fn record_value(&mut self, field: &Field, value: String) {
        let name = field.name();
        if name == "message" {
            self.message = redact_sensitive(&value);
        } else if is_allowed_field(name) {
            let safe = if name == "error" {
                redact_sensitive(&value)
            } else {
                value
            };
            self.fields.push(format!("{name}={safe}"));
        }
    }
}

impl Visit for SafeVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.record_value(field, format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_value(field, value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.record_value(field, value.to_string());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.record_value(field, value.to_string());
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.record_value(field, format!("{value:.3}"));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.record_value(field, value.to_string());
    }
}

pub struct RingLayer {
    ring: Arc<LogRing>,
}

impl RingLayer {
    pub fn new(ring: Arc<LogRing>) -> Self {
        Self { ring }
    }
}

impl<S: Subscriber> Layer<S> for RingLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut visitor = SafeVisitor::new();
        event.record(&mut visitor);
        let meta = event.metadata();
        let level = match *meta.level() {
            Level::ERROR => "ERROR",
            Level::WARN => "WARN",
            Level::INFO => "INFO",
            Level::DEBUG => "DEBUG",
            Level::TRACE => "TRACE",
        };
        let _ = self.ring.push(
            level,
            meta.target(),
            visitor.message,
            visitor.fields.join(" "),
        );
    }
}

pub fn prune_old_logs(dir: &Path, keep: usize) {
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = read
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("sally.log"))
        .collect();
    if files.len() <= keep {
        return;
    }
    files.sort_by_key(|e| e.file_name());
    let to_remove = files.len() - keep;
    for entry in files.into_iter().take(to_remove) {
        let _ = fs::remove_file(entry.path());
    }
}

pub fn init_file_appender(
    log_dir: &Path,
) -> Result<
    (
        tracing_appender::non_blocking::NonBlocking,
        tracing_appender::non_blocking::WorkerGuard,
    ),
    String,
> {
    fs::create_dir_all(log_dir).map_err(|e| format!("create log dir: {e}"))?;
    prune_old_logs(log_dir, MAX_LOG_FILES);
    let file_appender = tracing_appender::rolling::daily(log_dir, "sally.log");
    Ok(tracing_appender::non_blocking(file_appender))
}

fn format_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let day_secs = secs % 86_400;
    let h = day_secs / 3_600;
    let m = (day_secs % 3_600) / 60;
    let s = day_secs % 60;
    format!("{h:02}:{m:02}:{s:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::prelude::*;

    #[test]
    fn allowlist_drops_sensitive_fields() {
        let ring = Arc::new(LogRing::new(16));
        let sub = tracing_subscriber::registry().with(RingLayer::new(Arc::clone(&ring)));
        tracing::subscriber::with_default(sub, || {
            tracing::info!(
                action = "connect",
                pairing_code = "SECRET_123456",
                screen_text = "PRIVATE_TEXT",
                "connecting"
            );
        });
        let entries = ring.entries();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].fields.contains("action=connect"));
        assert!(!entries[0].fields.contains("SECRET_123456"));
        assert!(!entries[0].fields.contains("PRIVATE_TEXT"));
    }

    #[test]
    fn redacts_windows_path_with_spaces() {
        let raw = r"could not read C:\Program Files\My Tools\scrcpy v5.2\adb.exe: access denied";
        let out = redact_sensitive_with_serial(raw, None);
        assert!(!out.contains("Program Files"));
        assert!(!out.contains("adb.exe"));
        assert_eq!(out, "could not read [path]: access denied");
    }

    #[test]
    fn redacts_unix_path_and_ip_with_port() {
        let raw = "adb failed pushing /data/local/tmp/scrcpy-server.jar to 192.168.1.42:5555";
        let out = redact_sensitive_with_serial(raw, None);
        assert!(!out.contains("/data/local/tmp"));
        assert!(!out.contains("192.168.1.42"));
        assert_eq!(out, "adb failed pushing [path] to [ip]");
    }

    #[test]
    fn redacts_exact_serial_without_flag_and_flag_serial() {
        let raw = "device V2502XYZ offline while running adb -s OTHER999 shell";
        let out = redact_sensitive_with_serial(raw, Some("V2502XYZ"));
        assert!(!out.contains("V2502XYZ"));
        assert!(!out.contains("OTHER999"));
        assert_eq!(
            out,
            "device [serial] offline while running adb -s [serial] shell"
        );
    }

    #[test]
    fn redacts_wireless_debugging_name() {
        let raw = "connection lost for adb-R5CT12345AB-x9Yz._adb-tls-connect._tcp on stream";
        let out = redact_sensitive_with_serial(raw, None);
        assert!(!out.contains("adb-R5CT12345AB"));
        assert!(!out.contains("_adb-tls-connect"));
        assert_eq!(out, "connection lost for [serial] on stream");
    }

    #[test]
    fn ring_layer_redacts_error_field() {
        let ring = Arc::new(LogRing::new(16));
        let sub = tracing_subscriber::registry().with(RingLayer::new(Arc::clone(&ring)));
        tracing::subscriber::with_default(sub, || {
            tracing::warn!(
                action = "reconnect",
                error = r"connect 10.0.0.5:41234 failed at C:\Users\Jane Doe\scrcpy\adb.exe",
                "stream ended; retrying"
            );
        });
        let entries = ring.entries();
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].fields.contains("10.0.0.5"));
        assert!(!entries[0].fields.contains("Jane Doe"));
        assert!(entries[0].fields.contains("[ip]"));
        assert!(entries[0].fields.contains("[path]"));
    }
}
