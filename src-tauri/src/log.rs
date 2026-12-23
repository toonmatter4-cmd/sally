//! Structured privacy-safe logging (adapted from tally's `log.rs`).
//! Strict allowlist: screen content, pairing codes, and unknown fields are always dropped.

use serde::Serialize;
use std::collections::VecDeque;
use std::fmt;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::Layer;

pub const MAX_ENTRIES: usize = 2000;
pub const MAX_LOG_FILES: usize = 5;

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
            self.message = value;
        } else if is_allowed_field(name) {
            self.fields.push(format!("{name}={value}"));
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
}
