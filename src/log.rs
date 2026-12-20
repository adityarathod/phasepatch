use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use termcolor::{ColorChoice, ColorSpec, StandardStream, WriteColor};

const MAX_LOG_ENTRIES: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Debug = 0,
    Good = 1,
    Info = 2,
    Warning = 3,
    Error = 4,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    #[allow(dead_code)]
    pub id: u64,
    pub timestamp: String,
    pub level: LogLevel,
    pub source: String,
    pub message: String,
}

struct LoggerInner {
    entries: VecDeque<LogEntry>,
    next_id: u64,
    stdout: Option<StandardStream>,
    colours: [ColorSpec; 5],
}

pub struct Logger {
    debug_enabled: AtomicBool,
    inner: Mutex<LoggerInner>,
}

fn format_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        % 86_400;
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

// Strip sensitive query values before persisting or mirroring a diagnostic.
fn redact_diagnostic(message: &str) -> String {
    let mut redacted = message.to_string();
    for key in [
        "license=",
        "licensekey=",
        "access_token=",
        "api_key=",
        "token=",
    ] {
        let mut cursor = 0;
        while let Some(relative) = redacted[cursor..].to_ascii_lowercase().find(key) {
            let start = cursor + relative + key.len();
            let end = redacted[start..]
                .find(|ch: char| {
                    ch == '&' || ch == '#' || ch.is_whitespace() || ch == '"' || ch == '\''
                })
                .map_or(redacted.len(), |relative| start + relative);
            redacted.replace_range(start..end, "[redacted]");
            cursor = start + "[redacted]".len();
        }
    }
    redacted
}

impl Logger {
    pub fn new(debug_enabled: bool) -> Self {
        Self::new_with_stdout(debug_enabled, false)
    }

    pub fn new_cli(debug_enabled: bool) -> Self {
        Self::new_with_stdout(debug_enabled, true)
    }

    pub fn new_with_stdout(debug_enabled: bool, mirror_stdout: bool) -> Self {
        let mut colours = core::array::from_fn(|_| ColorSpec::new());
        colours[0].set_fg(Some(termcolor::Color::Cyan));
        colours[1].set_fg(Some(termcolor::Color::Green));
        colours[2].set_fg(Some(termcolor::Color::White));
        colours[3].set_fg(Some(termcolor::Color::Yellow));
        colours[4].set_fg(Some(termcolor::Color::Red));

        let stdout = if mirror_stdout {
            Some(StandardStream::stdout(ColorChoice::Auto))
        } else {
            None
        };

        Logger {
            debug_enabled: AtomicBool::new(debug_enabled),
            inner: Mutex::new(LoggerInner {
                entries: VecDeque::with_capacity(MAX_LOG_ENTRIES),
                next_id: 0,
                stdout,
                colours,
            }),
        }
    }

    pub fn set_debug_enabled(&self, enabled: bool) {
        self.debug_enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn debug_enabled(&self) -> bool {
        self.debug_enabled.load(Ordering::Relaxed)
    }

    pub fn log(&self, source: &str, message: &str, level: LogLevel) {
        if !self.debug_enabled() && level == LogLevel::Debug {
            return;
        }

        let message = redact_diagnostic(message);
        let timestamp = format_timestamp();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.next_id;
        inner.next_id = inner.next_id.wrapping_add(1);

        if inner.entries.len() >= MAX_LOG_ENTRIES {
            inner.entries.pop_front();
        }
        inner.entries.push_back(LogEntry {
            id,
            timestamp,
            level,
            source: source.to_string(),
            message: message.clone(),
        });

        let colour = inner.colours[level as usize].clone();
        if let Some(stdout) = inner.stdout.as_mut() {
            let _ = stdout.set_color(&colour);
            let _ = writeln!(stdout, "[{source}]  {message}");
            let _ = stdout.reset();
        }
    }

    pub fn debug(&self, source: &str, message: &str) {
        self.log(source, message, LogLevel::Debug);
    }

    pub fn good(&self, source: &str, message: &str) {
        self.log(source, message, LogLevel::Good);
    }

    pub fn info(&self, source: &str, message: &str) {
        self.log(source, message, LogLevel::Info);
    }

    pub fn warning(&self, source: &str, message: &str) {
        self.log(source, message, LogLevel::Warning);
    }

    pub fn error(&self, source: &str, message: &str) {
        self.log(source, message, LogLevel::Error);
    }

    pub fn entries_snapshot(&self) -> Vec<LogEntry> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.entries.iter().cloned().collect()
    }

    pub fn version(&self) -> u64 {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.next_id
    }

    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.entries.clear();
        inner.next_id = inner.next_id.wrapping_add(1);
    }

    pub fn counts(&self) -> (usize, usize) {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut warnings = 0;
        let mut errors = 0;
        for entry in &inner.entries {
            match entry.level {
                LogLevel::Warning => warnings += 1,
                LogLevel::Error => errors += 1,
                _ => {}
            }
        }
        (warnings, errors)
    }
}

#[derive(Clone)]
pub struct ScopedLogger {
    pub logger: Arc<Logger>,
    source: String,
}

impl ScopedLogger {
    pub fn new(logger: &Arc<Logger>, source: &str) -> Self {
        ScopedLogger {
            logger: logger.clone(),
            source: source.to_string(),
        }
    }

    pub fn debug(&self, message: &str) {
        self.logger.debug(&self.source, message);
    }

    pub fn good(&self, message: &str) {
        self.logger.good(&self.source, message);
    }

    pub fn info(&self, message: &str) {
        self.logger.info(&self.source, message);
    }

    pub fn warn(&self, message: &str) {
        self.logger.warning(&self.source, message);
    }

    pub fn err(&self, message: &str) {
        self.logger.error(&self.source, message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn diagnostics_redact_license_and_tokens() {
        let logger = Logger::new(true);
        logger.debug(
            "Update",
            "Request https://host/offsets?license=secret&version=2&access_token=private",
        );
        let entry = logger.entries_snapshot().pop().unwrap();
        assert_eq!(
            entry.message,
            "Request https://host/offsets?license=[redacted]&version=2&access_token=[redacted]"
        );
    }

    #[test]
    fn logger_is_send_sync_and_tracks_ring_buffer_and_counts() {
        assert_send_sync::<Logger>();
        assert_send_sync::<ScopedLogger>();

        let logger = Arc::new(Logger::new(false));
        let scoped = ScopedLogger::new(&logger, "Test");

        scoped.debug("hidden");
        assert_eq!(logger.entries_snapshot().len(), 0);

        logger.set_debug_enabled(true);
        scoped.debug("shown");
        scoped.info("hello");
        scoped.warn("careful");
        scoped.err("boom");

        assert_eq!(logger.counts(), (1, 1));
        let snap = logger.entries_snapshot();
        assert_eq!(snap.len(), 4);
        assert_eq!(snap[0].level, LogLevel::Debug);
        assert_eq!(snap[0].timestamp.len(), 8);
        assert_eq!(&snap[0].timestamp[2..3], ":");
        assert_eq!(&snap[0].timestamp[5..6], ":");

        let ver_before_clear = logger.version();
        logger.clear();
        assert!(logger.version() > ver_before_clear);
        assert_eq!(logger.counts(), (0, 0));
        assert!(logger.entries_snapshot().is_empty());
    }
}
