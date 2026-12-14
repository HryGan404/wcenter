//! Bounded current-user diagnostics for Windows.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::effects::diagnostics::{
    DiagnosticSink, Diagnostics as DiagnosticsEffect, LocalTimeFormatter, TimeSource,
};

pub const LOG_LIMIT: u64 = 1_048_576;

pub fn log_path(local_app_data: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let root = local_app_data
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| is_absolute_path(path))?;
    let resolved = if is_drive_path(&root) {
        PathBuf::from(
            root.to_string_lossy()
                .trim_end_matches(['/', '\\'])
                .to_owned()
                + r"\wcenter\logs\wcenter.log",
        )
    } else {
        root.join("wcenter/logs/wcenter.log")
    };
    Some(resolved)
}

fn is_absolute_path(path: &Path) -> bool {
    is_drive_absolute_path(path) || path.is_absolute()
}

fn is_drive_path(path: &Path) -> bool {
    path.to_string_lossy()
        .as_bytes()
        .get(1)
        .is_some_and(|separator| *separator == b':')
}

fn is_drive_absolute_path(path: &Path) -> bool {
    let value = path.to_string_lossy();
    let bytes = value.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && matches!(bytes.get(2), Some(b'/' | b'\\'))
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn drive_relative_paths_are_not_absolute() {
        assert!(!is_absolute_path(Path::new(r"C:relative\wcenter.log")));
        assert!(is_absolute_path(Path::new(r"C:\absolute\wcenter.log")));
        assert!(is_absolute_path(Path::new(r"C:/absolute/wcenter.log")));
    }
}

pub trait FileEffect {
    fn create_dir_all(&self, path: &Path) -> std::io::Result<()>;
    fn metadata_len(&self, path: &Path) -> std::io::Result<Option<u64>>;
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()>;
    fn remove_file(&self, path: &Path) -> std::io::Result<()>;
    fn append(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()>;
    fn list(&self, path: &Path) -> std::io::Result<Option<Vec<PathBuf>>>;
}

pub struct StdFileEffect;

impl FileEffect for StdFileEffect {
    fn create_dir_all(&self, path: &Path) -> std::io::Result<()> {
        fs::create_dir_all(path)
    }

    fn metadata_len(&self, path: &Path) -> std::io::Result<Option<u64>> {
        match fs::metadata(path) {
            Ok(metadata) => Ok(Some(metadata.len())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        fs::rename(from, to)
    }

    fn remove_file(&self, path: &Path) -> std::io::Result<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn append(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(bytes)?;
        file.flush()
    }

    fn list(&self, path: &Path) -> std::io::Result<Option<Vec<PathBuf>>> {
        match fs::read_dir(path) {
            Ok(entries) => entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<std::io::Result<Vec<_>>>()
                .map(Some),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

pub struct WindowsDiagnostics<F = StdFileEffect> {
    path: Option<PathBuf>,
    files: F,
    now: TimeSource,
    format_local_time: LocalTimeFormatter,
    fallback: DiagnosticSink,
    rotation: Mutex<()>,
}

impl WindowsDiagnostics<StdFileEffect> {
    pub fn from_environment() -> Self {
        Self {
            path: log_path(std::env::var_os("LOCALAPPDATA")),
            files: StdFileEffect,
            now: Arc::new(SystemTime::now),
            format_local_time: Arc::new(format_local_timestamp),
            fallback: Arc::new(stderr_diagnostic),
            rotation: Mutex::new(()),
        }
    }
}

impl<F: FileEffect> WindowsDiagnostics<F> {
    pub fn with_effects(
        path: Option<PathBuf>,
        files: F,
        now: TimeSource,
        format_local_time: LocalTimeFormatter,
        fallback: DiagnosticSink,
    ) -> Self {
        Self {
            path,
            files,
            now,
            format_local_time,
            fallback,
            rotation: Mutex::new(()),
        }
    }

    pub fn diagnostic(&self, message: &str) {
        let timestamp = (self.format_local_time)((self.now)());
        let entry = format!("[{timestamp}] {message}\n");
        (self.fallback)(&entry);
        if let Some(path) = &self.path {
            if let Err(error) = self.append(path, &entry) {
                (self.fallback)(&format!(
                    "log error: failed to write diagnostics to {}: {error}",
                    path.display()
                ));
            }
        }
    }

    fn append(&self, path: &Path, entry: &str) -> std::io::Result<()> {
        if !is_absolute_path(path) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "log path is not absolute",
            ));
        }
        if entry.len() as u64 > LOG_LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "log entry exceeds the file size limit",
            ));
        }
        let parent = path.parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "log path has no parent")
        })?;
        let _guard = self
            .rotation
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        self.files.create_dir_all(parent)?;
        let older = older_path(path);
        let current_len = self.files.metadata_len(path)?.unwrap_or(0);
        if current_len > 0 && current_len.saturating_add(entry.len() as u64) > LOG_LIMIT {
            if self.files.metadata_len(&older)?.is_some() {
                self.files.remove_file(&older)?;
            }
            self.files.rename(path, &older)?;
        }
        if self
            .files
            .metadata_len(&older)?
            .is_some_and(|length| length > LOG_LIMIT)
        {
            self.files.remove_file(&older)?;
        }
        remove_extra_archives(&self.files, path, &older)?;
        self.files.append(path, entry.as_bytes())
    }
}

fn remove_extra_archives<F: FileEffect>(
    files: &F,
    current: &Path,
    older: &Path,
) -> std::io::Result<()> {
    let Some(parent) = current.parent() else {
        return Ok(());
    };
    let Some(file_name) = current.file_name().and_then(|name| name.to_str()) else {
        return Ok(());
    };
    let Some(entries) = files.list(parent)? else {
        return Ok(());
    };
    for entry in entries {
        if entry == older {
            continue;
        }
        let Some(name) = entry.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.starts_with(file_name)
            && name
                .strip_prefix(file_name)
                .is_some_and(|suffix| suffix.starts_with('.'))
            && name != format!("{file_name}.lock")
        {
            files.remove_file(&entry)?;
        }
    }
    Ok(())
}

impl<F: FileEffect> DiagnosticsEffect for WindowsDiagnostics<F> {
    fn diagnostic(&self, message: &str) {
        Self::diagnostic(self, message);
    }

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
        self.diagnostic(&format!(
            "trigger window={} original=({}, {}, {}, {}) target=({}, {}, {}, {})",
            outcome.window,
            outcome.original.x,
            outcome.original.y,
            outcome.original.width,
            outcome.original.height,
            outcome.target.x,
            outcome.target.y,
            outcome.target.width,
            outcome.target.height
        ));
        self.diagnostic(&format!(
            "trigger work_area={} rect=({}, {}, {}, {}) source={:?} source_fallback={:?} selection_fallback={:?}",
            outcome.work_area.candidate.index,
            outcome.work_area.candidate.rect.x,
            outcome.work_area.candidate.rect.y,
            outcome.work_area.candidate.rect.width,
            outcome.work_area.candidate.rect.height,
            outcome.work_area_source,
            outcome.work_area_source_fallback,
            outcome.work_area.fallback,
        ));
    }

    fn trigger_skipped(&self, window: Option<u32>, reason: &str) {
        match window {
            Some(window) => self.diagnostic(&format!("trigger skipped window={window}: {reason}")),
            None => self.diagnostic(&format!("trigger skipped: {reason}")),
        }
    }

    fn window_system_warning(&self, message: &str) {
        self.diagnostic(&format!("Windows warning: {message}"));
    }

    fn window_system_error(&self, error: &str) {
        self.diagnostic(&format!("Windows error: {error}"));
    }

    fn control_error(&self, error: &str) {
        self.diagnostic(&format!("control error: {error}"));
    }

    fn tray_error(&self, error: &str) {
        self.diagnostic(&format!("tray error: {error}"));
    }

    fn autostart_error(&self, error: &str) {
        self.diagnostic(&format!("autostart error: {error}"));
    }
}

pub fn stderr_diagnostic(message: &str) {
    let mut stderr = std::io::stderr().lock();
    let _ = writeln!(stderr, "{message}");
}

fn older_path(path: &Path) -> PathBuf {
    let mut older = path.as_os_str().to_os_string();
    older.push(".1");
    PathBuf::from(older)
}

pub fn local_timestamp() -> String {
    format_local_timestamp(SystemTime::now())
}

fn format_local_timestamp(now: SystemTime) -> String {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows_sys::Win32::System::Time::FileTimeToSystemTime;

        let duration = match now.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(duration) => duration,
            Err(_) => {
                return "1970-01-01 00:00:00".into();
            }
        };
        const WINDOWS_EPOCH_OFFSET_SECONDS: u64 = 11_644_473_600;
        const TICKS_PER_SECOND: u64 = 10_000_000;
        let ticks = duration
            .as_secs()
            .saturating_add(WINDOWS_EPOCH_OFFSET_SECONDS)
            .saturating_mul(TICKS_PER_SECOND)
            .saturating_add(u64::from(duration.subsec_nanos() / 100));
        let filetime = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let mut system_time = SYSTEMTIME::default();
        // SAFETY: both pointers refer to initialized, writable storage.
        if unsafe { FileTimeToSystemTime(&filetime, &mut system_time) } == 0 {
            return "1970-01-01 00:00:00".into();
        }
        let mut time_zone = windows_sys::Win32::System::Time::TIME_ZONE_INFORMATION::default();
        let mut local = SYSTEMTIME::default();
        // SAFETY: all pointers refer to initialized, writable storage.
        let converted = unsafe {
            windows_sys::Win32::System::Time::GetTimeZoneInformation(&mut time_zone);
            windows_sys::Win32::System::Time::SystemTimeToTzSpecificLocalTime(
                &time_zone,
                &system_time,
                &mut local,
            )
        };
        if converted == 0 {
            return "1970-01-01 00:00:00".into();
        }
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let seconds = now
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        let days = (seconds / 86_400) as i64;
        let seconds_of_day = seconds % 86_400;
        let (year, month, day) = civil_from_days(days);
        let hour = seconds_of_day / 3_600;
        let minute = (seconds_of_day % 3_600) / 60;
        let second = seconds_of_day % 60;
        format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
    }
}

#[cfg(not(target_os = "windows"))]
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let days = days_since_epoch + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;
    use crate::application::{Rect, TriggerOutcome, WorkAreaSelection};
    use crate::system::WorkAreaCandidate;

    #[derive(Default)]
    struct MemoryFiles {
        files: Mutex<HashMap<PathBuf, Vec<u8>>>,
        fail_on_append: Mutex<bool>,
    }

    impl FileEffect for MemoryFiles {
        fn create_dir_all(&self, _path: &Path) -> std::io::Result<()> {
            Ok(())
        }

        fn metadata_len(&self, path: &Path) -> std::io::Result<Option<u64>> {
            Ok(self
                .files
                .lock()
                .expect("file mutex")
                .get(path)
                .map(|bytes| bytes.len() as u64))
        }

        fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
            let mut files = self.files.lock().expect("file mutex");
            let contents = files
                .remove(from)
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
            files.insert(to.to_path_buf(), contents);
            Ok(())
        }

        fn remove_file(&self, path: &Path) -> std::io::Result<()> {
            self.files.lock().expect("file mutex").remove(path);
            Ok(())
        }

        fn append(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            if *self.fail_on_append.lock().expect("failure mutex") {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "injected unavailable storage",
                ));
            }
            self.files
                .lock()
                .expect("file mutex")
                .entry(path.to_path_buf())
                .or_default()
                .extend_from_slice(bytes);
            Ok(())
        }

        fn list(&self, path: &Path) -> std::io::Result<Option<Vec<PathBuf>>> {
            Ok(Some(
                self.files
                    .lock()
                    .expect("file mutex")
                    .keys()
                    .filter(|candidate| candidate.parent() == Some(path))
                    .cloned()
                    .collect(),
            ))
        }
    }

    fn recording_fallback() -> (DiagnosticSink, Arc<Mutex<Vec<String>>>) {
        let messages = Arc::new(Mutex::new(Vec::new()));
        let capture = Arc::clone(&messages);
        (
            Arc::new(move |message| {
                capture.lock().expect("fallback mutex").push(message.into());
            }),
            messages,
        )
    }

    fn test_now() -> SystemTime {
        SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_797_222_896)
    }

    fn diagnostics(
        files: MemoryFiles,
        fallback: DiagnosticSink,
    ) -> WindowsDiagnostics<MemoryFiles> {
        WindowsDiagnostics::with_effects(
            Some(PathBuf::from(
                r"C:\Users\Test\AppData\Local\wcenter\logs\wcenter.log",
            )),
            files,
            Arc::new(test_now),
            Arc::new(|_| "2026-12-14 04:34:56".into()),
            fallback,
        )
    }

    fn outcome() -> TriggerOutcome {
        TriggerOutcome {
            window: 42,
            original: Rect {
                x: 10,
                y: 20,
                width: 300,
                height: 200,
            },
            target: Rect {
                x: 490,
                y: 400,
                width: 300,
                height: 200,
            },
            work_area: WorkAreaSelection {
                candidate: WorkAreaCandidate {
                    index: 2,
                    rect: Rect {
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
        }
    }

    #[test]
    fn local_app_data_resolves_the_per_user_log_path() {
        assert_eq!(
            log_path(Some(r"C:\Users\Test\AppData\Local".into())),
            Some(PathBuf::from(
                r"C:\Users\Test\AppData\Local\wcenter\logs\wcenter.log"
            ))
        );
        assert_eq!(log_path(None), None);
        assert_eq!(log_path(Some("relative".into())), None);
        assert_eq!(log_path(Some(r"C:relative".into())), None);
    }

    #[test]
    fn timestamp_conversion_uses_the_injected_instant() {
        let later = test_now() + std::time::Duration::from_secs(86_400);
        assert_ne!(
            format_local_timestamp(test_now()),
            format_local_timestamp(later)
        );
    }

    #[test]
    fn diagnostic_writes_use_the_injected_instant_and_formatter() {
        let files = MemoryFiles::default();
        let (fallback, messages) = recording_fallback();
        let logger = WindowsDiagnostics::with_effects(
            None,
            files,
            Arc::new(test_now),
            Arc::new(|time| {
                format!(
                    "injected:{}",
                    time.duration_since(SystemTime::UNIX_EPOCH)
                        .expect("test instant follows Unix epoch")
                        .as_secs()
                )
            }),
            fallback,
        );

        logger.diagnostic("entry");

        assert_eq!(
            *messages.lock().expect("fallback mutex"),
            ["[injected:1797222896] entry\n"]
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn injected_instant_is_formatted_as_utc_on_non_windows_hosts() {
        assert_eq!(format_local_timestamp(test_now()), "2026-12-14 04:34:56");
    }

    #[test]
    fn rotation_retains_exactly_one_bounded_previous_log() {
        let path = PathBuf::from(r"C:\logs\wcenter.log");
        let older = older_path(&path);
        let files = MemoryFiles::default();
        files
            .files
            .lock()
            .expect("file mutex")
            .insert(path.clone(), vec![b'x'; LOG_LIMIT as usize]);
        let logger = WindowsDiagnostics::with_effects(
            Some(path.clone()),
            files,
            Arc::new(test_now),
            Arc::new(|_| "2026-12-14 04:34:56".into()),
            Arc::new(|_| {}),
        );

        logger.diagnostic("entry");

        let files = logger.files.files.lock().expect("file mutex");
        assert_eq!(
            files.get(&older).expect("older log").len(),
            LOG_LIMIT as usize
        );
        assert_eq!(
            files.get(&path).expect("current log"),
            b"[2026-12-14 04:34:56] entry\n"
        );
        assert_eq!(files.len(), 2);
    }

    #[test]
    fn concurrent_rotation_keeps_both_logs_bounded_and_retained() {
        let path = PathBuf::from(r"C:\logs\wcenter.log");
        let older = older_path(&path);
        let files = MemoryFiles::default();
        {
            let mut files = files.files.lock().expect("file mutex");
            files.insert(path.clone(), vec![b'x'; LOG_LIMIT as usize - 40]);
            files.insert(older.clone(), b"old\n".to_vec());
        }
        let logger = Arc::new(WindowsDiagnostics::with_effects(
            Some(path.clone()),
            files,
            Arc::new(test_now),
            Arc::new(|_| "2026-12-14 04:34:56".into()),
            Arc::new(|_| {}),
        ));

        let threads = (0..2)
            .map(|_| {
                let logger = Arc::clone(&logger);
                std::thread::spawn(move || logger.diagnostic("entry"))
            })
            .collect::<Vec<_>>();
        for thread in threads {
            thread.join().expect("diagnostic thread");
        }

        let files = logger.files.files.lock().expect("file mutex");
        let current = files.get(&path).expect("current log");
        let previous = files.get(&older).expect("previous log");
        assert!(current.len() <= LOG_LIMIT as usize);
        assert!(previous.len() <= LOG_LIMIT as usize);
        assert_eq!(files.len(), 2);
    }

    #[test]
    fn oversized_current_is_bounded_and_extra_archives_are_removed() {
        let path = PathBuf::from(r"C:\logs\wcenter.log");
        let older = older_path(&path);
        let extra = PathBuf::from(r"C:\logs\wcenter.log.2");
        let files = MemoryFiles::default();
        {
            let mut files = files.files.lock().expect("file mutex");
            files.insert(path.clone(), b"new\n".to_vec());
            files.insert(older.clone(), vec![b'x'; LOG_LIMIT as usize + 10]);
            files.insert(extra.clone(), b"extra".to_vec());
        }
        let logger = WindowsDiagnostics::with_effects(
            Some(path.clone()),
            files,
            Arc::new(test_now),
            Arc::new(|_| "2026-12-14 04:34:56".into()),
            Arc::new(|_| {}),
        );

        logger.diagnostic("entry");

        let files = logger.files.files.lock().expect("file mutex");
        assert_eq!(files.len(), 1);
        assert!(files.get(&older).is_none());
        assert!(files.get(&extra).is_none());
        assert_eq!(
            files.get(&path).expect("current log"),
            b"new\n[2026-12-14 04:34:56] entry\n"
        );
    }

    #[test]
    fn unavailable_storage_falls_back_to_stderr_without_disabling_diagnostics() {
        let files = MemoryFiles::default();
        *files.fail_on_append.lock().expect("failure mutex") = true;
        let (fallback, messages) = recording_fallback();
        let logger = diagnostics(files, fallback);

        logger.started();
        logger.trigger_skipped(Some(7), "hidden");

        let messages = messages.lock().expect("fallback mutex");
        assert!(
            messages
                .iter()
                .any(|message| message.contains("wcenter started"))
        );
        assert!(
            messages
                .iter()
                .any(|message| message.contains("trigger skipped window=7"))
        );
        assert!(
            messages
                .iter()
                .any(|message| message.contains("log error:"))
        );
    }

    #[test]
    fn missing_local_app_data_keeps_diagnostics_available_via_fallback() {
        let files = MemoryFiles::default();
        let (fallback, messages) = recording_fallback();
        let logger = WindowsDiagnostics::with_effects(
            log_path(None),
            files,
            Arc::new(test_now),
            Arc::new(|_| "2026-12-14 04:34:56".into()),
            fallback,
        );

        logger.started();

        assert_eq!(
            *messages.lock().expect("fallback mutex"),
            ["[2026-12-14 04:34:56] wcenter started\n"]
        );
    }

    #[test]
    fn records_required_facts_without_window_identity_or_keys() {
        let files = MemoryFiles::default();
        let (fallback, _) = recording_fallback();
        let logger = diagnostics(files, fallback);

        logger.started();
        logger.trigger_registered();
        logger.trigger_succeeded(outcome());
        logger.trigger_skipped(Some(42), "permission restricted");
        logger.window_system_error("move failed");
        logger.control_error("pipe unavailable");
        logger.tray_error("shell unavailable");
        logger.autostart_error("registry denied");
        logger.stopped();

        let path = PathBuf::from(r"C:\Users\Test\AppData\Local\wcenter\logs\wcenter.log");
        let text = String::from_utf8(
            logger
                .files
                .files
                .lock()
                .expect("file mutex")
                .get(&path)
                .expect("diagnostics")
                .clone(),
        )
        .expect("UTF-8 diagnostics");
        for required in [
            "wcenter started",
            "trigger Ctrl+Alt+C registered",
            "trigger window=42",
            "original=(10, 20, 300, 200)",
            "target=(490, 400, 300, 200)",
            "work_area=2",
            "rect=(0, 0, 1280, 1000)",
            "permission restricted",
            "Windows error: move failed",
            "control error:",
            "tray error:",
            "autostart error:",
            "wcenter stopped",
        ] {
            assert!(text.contains(required), "missing {required}");
        }
        for forbidden in [
            "window title",
            "process name",
            "application name",
            "keystroke",
        ] {
            assert!(!text.contains(forbidden), "privacy leak: {forbidden}");
        }
    }
}
