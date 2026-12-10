//! Bounded diagnostics for the resident application.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub type DiagnosticSink = Arc<dyn Fn(&str) + Send + Sync>;
pub type Clock = Arc<dyn Fn() -> String + Send + Sync>;

const LOG_LIMIT: u64 = 1_048_576;

pub trait Diagnostics {
    fn started(&self);
    fn stopped(&self);
    fn paused(&self);
    fn resumed(&self);
    fn trigger_registered(&self);
    fn trigger_registration_failed(&self, error: &str);
    fn trigger_succeeded(&self, outcome: crate::application::TriggerOutcome);
    fn trigger_skipped(&self, window: Option<u32>, reason: &str);
    fn x11_warning(&self, message: &str);
    fn x11_error(&self, error: &str);
    fn dbus_error(&self, error: &str);
    fn tray_error(&self, error: &str);
    fn autostart_error(&self, error: &str);
}

pub struct NoopDiagnostics;

impl Diagnostics for NoopDiagnostics {
    fn started(&self) {}
    fn stopped(&self) {}
    fn paused(&self) {}
    fn resumed(&self) {}
    fn trigger_registered(&self) {}
    fn trigger_registration_failed(&self, _error: &str) {}
    fn trigger_succeeded(&self, _outcome: crate::application::TriggerOutcome) {}
    fn trigger_skipped(&self, _window: Option<u32>, _reason: &str) {}
    fn x11_warning(&self, _message: &str) {}
    fn x11_error(&self, _error: &str) {}
    fn dbus_error(&self, _error: &str) {}
    fn tray_error(&self, _error: &str) {}
    fn autostart_error(&self, _error: &str) {}
}

pub fn log_path() -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from(".local/state"));
    state.join("wcenter/wcenter.log")
}

pub struct FileDiagnostics {
    path: PathBuf,
    clock: Clock,
    fallback: DiagnosticSink,
}

impl FileDiagnostics {
    pub fn from_environment() -> Self {
        Self::with_clock(
            log_path(),
            Arc::new(local_timestamp),
            Arc::new(|message| eprintln!("{message}")),
        )
    }

    pub fn with_clock(path: PathBuf, clock: Clock, fallback: DiagnosticSink) -> Self {
        Self {
            path,
            clock,
            fallback,
        }
    }

    fn append_message(&self, message: &str) -> std::io::Result<()> {
        let entry = format!("[{}] {message}\n", (self.clock)());
        self.append(&entry)
    }

    pub fn diagnostic(&self, message: &str) {
        (self.fallback)(message);
        if self.append_message(message).is_err() {
            (self.fallback)("log error: failed to write the diagnostics file");
        }
    }

    fn append(&self, entry: &str) -> std::io::Result<()> {
        let Some(parent) = self.path.parent() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "log path has no parent",
            ));
        };
        fs::create_dir_all(parent)?;
        let current_len = match fs::metadata(&self.path) {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error),
        };
        if current_len.saturating_add(entry.len() as u64) > LOG_LIMIT {
            if entry.len() as u64 > LOG_LIMIT {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "log entry exceeds the file size limit",
                ));
            }
            let old = self.path.with_extension("log.1");
            match fs::rename(&self.path, &old) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            remove_additional_archives(parent, &self.path)?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(entry.as_bytes())?;
        file.flush()
    }
}

fn remove_additional_archives(
    parent: &std::path::Path,
    current: &std::path::Path,
) -> std::io::Result<()> {
    let Some(current_name) = current.file_name().and_then(|name| name.to_str()) else {
        return Ok(());
    };
    let archive_prefix = format!("{current_name}.");
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with(&archive_prefix)
            && name != format!("{current_name}.1")
            && entry.file_type()?.is_file()
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

impl Diagnostics for FileDiagnostics {
    fn started(&self) {
        self.diagnostic("wcenter started");
    }

    fn stopped(&self) {
        self.diagnostic("wcenter stopped");
    }

    fn paused(&self) {
        self.diagnostic("paused");
    }

    fn resumed(&self) {
        self.diagnostic("resumed");
    }

    fn trigger_registered(&self) {
        self.diagnostic("trigger Ctrl+Alt+C registered");
    }

    fn trigger_registration_failed(&self, error: &str) {
        self.diagnostic(&format!("trigger Ctrl+Alt+C registration failed: {error}"));
    }

    fn trigger_succeeded(&self, outcome: crate::application::TriggerOutcome) {
        let window = outcome.window;
        let original = outcome.original;
        let target = outcome.target;
        self.diagnostic(&format!(
            "trigger window={window} original=({}, {}, {}, {}) target=({}, {}, {}, {})",
            original.x,
            original.y,
            original.width,
            original.height,
            target.x,
            target.y,
            target.width,
            target.height
        ));
        let work_area = outcome.work_area;
        self.diagnostic(&format!(
            "trigger work_area={} rect=({}, {}, {}, {}) source={:?} source_fallback={:?} selection_fallback={:?}",
            work_area.candidate.index,
            work_area.candidate.rect.x,
            work_area.candidate.rect.y,
            work_area.candidate.rect.width,
            work_area.candidate.rect.height,
            outcome.work_area_source,
            outcome.work_area_source_fallback,
            work_area.fallback,
        ));
    }

    fn trigger_skipped(&self, window: Option<u32>, reason: &str) {
        match window {
            Some(window) => self.diagnostic(&format!("trigger skipped window={window}: {reason}")),
            None => self.diagnostic(&format!("trigger skipped: {reason}")),
        }
    }

    fn x11_warning(&self, message: &str) {
        self.diagnostic(&format!("X11 warning: {message}"));
    }

    fn x11_error(&self, error: &str) {
        self.diagnostic(&format!("X11 error: {error}"));
    }

    fn dbus_error(&self, error: &str) {
        self.diagnostic(&format!("D-Bus error: {error}"));
    }

    fn tray_error(&self, error: &str) {
        self.diagnostic(&format!("tray error: {error}"));
    }

    fn autostart_error(&self, error: &str) {
        self.diagnostic(&format!("autostart error: {error}"));
    }
}

/// Writes diagnostics to stderr and, best effort, the user log. A broken log
/// must never block X11 startup or centering.
pub fn diagnostic(message: &str) {
    FileDiagnostics::from_environment().diagnostic(message);
}

pub fn local_timestamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    local_timestamp_from_unix(seconds)
}

fn local_timestamp_from_unix(seconds: u64) -> String {
    let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
    let timestamp = seconds.min(libc::time_t::MAX as u64) as libc::time_t;
    // SAFETY: `timestamp` and `tm` point to valid storage for libc::localtime_r.
    let converted = unsafe { libc::localtime_r(&timestamp, &mut tm) };
    if converted.is_null() {
        return "1970-01-01 00:00:00".to_owned();
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct TemporaryDirectory(PathBuf);

    impl TemporaryDirectory {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "wcenter-logging-{label}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("system clock after Unix epoch")
                    .as_nanos()
            ));
            fs::create_dir_all(&path).expect("create temporary log directory");
            Self(path)
        }
    }

    impl Drop for TemporaryDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    unsafe extern "C" {
        fn tzset();
    }

    fn reset_timezone() {
        // SAFETY: tzset has no parameters and only refreshes libc's global
        // timezone state after this test changes TZ.
        unsafe { tzset() };
    }

    fn recording_fallback() -> (DiagnosticSink, Arc<Mutex<Vec<String>>>) {
        let messages = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&messages);
        let sink: DiagnosticSink = Arc::new(move |message| {
            captured
                .lock()
                .expect("fallback capture mutex poisoned")
                .push(message.to_owned());
        });
        (sink, messages)
    }

    #[test]
    fn log_path_is_under_the_xdg_state_directory() {
        let old = std::env::var_os("XDG_STATE_HOME");
        // SAFETY: this test is the only test that mutates this process variable.
        unsafe { std::env::set_var("XDG_STATE_HOME", "/tmp/wcenter-state-test") };
        assert_eq!(
            log_path(),
            PathBuf::from("/tmp/wcenter-state-test/wcenter/wcenter.log")
        );
        match old {
            Some(value) => unsafe { std::env::set_var("XDG_STATE_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_STATE_HOME") },
        }
    }

    #[test]
    fn a_write_that_exactly_fills_the_limit_does_not_rotate_but_the_next_write_does() {
        const LIMIT: usize = 1_048_576;
        const FIRST_ENTRY: &str = "[2026-01-02 03:04:05] boundary one\n";
        const SECOND_ENTRY: &str = "[2026-01-02 03:04:05] boundary two\n";

        let directory = TemporaryDirectory::new("rotation");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        let extra_path = directory.0.join("wcenter.log.2");
        let (fallback, messages) = recording_fallback();
        std::fs::write(&path, vec![b'x'; LIMIT - FIRST_ENTRY.len()])
            .expect("fill current log up to the boundary");
        std::fs::write(&extra_path, "extra archive").expect("write extra archive");
        std::fs::write(&old_path, "stale rotation").expect("write stale older log");
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        logger.diagnostic("boundary one");
        assert_eq!(
            std::fs::metadata(&path)
                .expect("read exact-boundary log")
                .len(),
            LIMIT as u64
        );
        assert_eq!(
            std::fs::read(&old_path).expect("read stale older log"),
            b"stale rotation"
        );
        assert_eq!(
            *messages.lock().expect("fallback messages"),
            vec!["boundary one".to_owned()]
        );

        logger.diagnostic("boundary two");
        let old = std::fs::read(&old_path).expect("read rotated log");
        let current = std::fs::read(&path).expect("read current log");
        assert_eq!(old.len(), LIMIT);
        assert!(old.ends_with(FIRST_ENTRY.as_bytes()));
        assert_eq!(current, SECOND_ENTRY.as_bytes());
        assert!(old.len() <= LIMIT);
        assert!(current.len() <= LIMIT);
        assert!(!extra_path.exists(), "additional archives must be removed");
        assert_eq!(
            *messages.lock().expect("fallback messages"),
            vec!["boundary one".to_owned(), "boundary two".to_owned()]
        );
    }

    #[test]
    fn an_unwritable_log_falls_back_to_stderr_without_returning_an_error() {
        let directory = TemporaryDirectory::new("failure");
        let blocked_parent = directory.0.join("not-a-directory");
        fs::write(&blocked_parent, "file").expect("create blocking file");
        let (fallback, messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            blocked_parent.join("wcenter.log"),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        logger.diagnostic("centering continued");

        assert_eq!(
            *messages.lock().expect("fallback messages"),
            vec![
                "centering continued".to_owned(),
                "log error: failed to write the diagnostics file".to_owned()
            ]
        );
    }

    #[test]
    fn an_oversized_entry_never_creates_a_log_file_above_the_limit() {
        let directory = TemporaryDirectory::new("oversized-entry");
        let path = directory.0.join("wcenter.log");
        let (fallback, messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );
        let oversized = "x".repeat(1_048_576);

        logger.diagnostic(&oversized);

        assert!(
            !path.exists(),
            "an entry larger than the limit must not be written"
        );
        assert_eq!(
            *messages.lock().expect("fallback messages"),
            vec![
                oversized,
                "log error: failed to write the diagnostics file".to_owned()
            ]
        );
    }

    #[test]
    fn local_timestamps_use_the_process_timezone() {
        let old = std::env::var_os("TZ");
        // SAFETY: this test serializes the only timezone mutation through the
        // module's temporary-file based tests; libc localtime reads this value.
        unsafe { std::env::set_var("TZ", "Asia/Shanghai") };
        reset_timezone();
        let formatted = local_timestamp_from_unix(0);
        match old {
            Some(value) => unsafe { std::env::set_var("TZ", value) },
            None => unsafe { std::env::remove_var("TZ") },
        }
        reset_timezone();
        assert_eq!(formatted, "1970-01-01 08:00:00");
    }

    #[test]
    fn required_diagnostics_include_lifecycle_trigger_and_errors_but_no_window_identity() {
        let directory = TemporaryDirectory::new("content");
        let path = directory.0.join("wcenter.log");
        let (fallback, messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        logger.started();
        logger.trigger_registered();
        logger.trigger_succeeded(crate::application::TriggerOutcome {
            window: 42,
            original: crate::application::Rect {
                x: 10,
                y: 20,
                width: 300,
                height: 200,
            },
            target: crate::application::Rect {
                x: 490,
                y: 400,
                width: 300,
                height: 200,
            },
            work_area: crate::application::WorkAreaSelection {
                candidate: crate::system::WorkAreaCandidate {
                    index: 0,
                    rect: crate::application::Rect {
                        x: 0,
                        y: 0,
                        width: 1280,
                        height: 1000,
                    },
                },
                fallback: None,
            },
            work_area_source: crate::system::WorkAreaSource::NetCurrentDesktop,
            work_area_source_fallback: None,
        });
        logger.trigger_skipped(Some(42), "Hidden");
        logger.x11_warning("_GTK_WORKAREAS unavailable");
        logger.tray_error("host unavailable");
        logger.paused();
        logger.resumed();
        logger.x11_error("connection closed");
        logger.dbus_error("bus unavailable");
        logger.autostart_error("permission denied");
        logger.stopped();

        let contents = fs::read_to_string(&path).expect("read complete diagnostics");
        for required in [
            "wcenter started",
            "trigger Ctrl+Alt+C registered",
            "trigger window=42",
            "original=(10, 20, 300, 200)",
            "target=(490, 400, 300, 200)",
            "trigger skipped window=42:",
            "Hidden",
            "X11 warning: _GTK_WORKAREAS unavailable",
            "paused",
            "resumed",
            "X11 error:",
            "D-Bus error:",
            "tray error:",
            "autostart error:",
            "wcenter stopped",
        ] {
            assert!(
                contents.contains(required),
                "missing diagnostic: {required}"
            );
        }
        for line in contents.lines() {
            assert!(
                line.starts_with("[2026-01-02 03:04:05] "),
                "diagnostic has no local timestamp: {line}"
            );
        }
        let captured = messages.lock().expect("fallback messages").clone();
        assert_eq!(captured.len(), contents.lines().count());
        for forbidden in [
            "Window title",
            "Firefox",
            "private document",
            "other user keystrokes",
        ] {
            assert!(
                !contents.contains(forbidden),
                "forbidden content: {forbidden}"
            );
        }
    }
}
