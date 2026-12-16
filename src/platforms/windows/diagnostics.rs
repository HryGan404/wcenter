//! Bounded current-user diagnostics for Windows.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(not(target_os = "windows"))]
use std::sync::Mutex;
use std::time::SystemTime;

use crate::effects::diagnostics::{
    DiagnosticSink, Diagnostics as DiagnosticsEffect, LocalTimeFormatter, TimeSource,
};
use crate::platforms::windows::path;

pub const LOG_LIMIT: u64 = 1_048_576;

pub fn log_path(local_app_data: Option<std::ffi::OsString>) -> Option<PathBuf> {
    let root = local_app_data
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path::is_absolute(path))?;
    let resolved = if path::has_drive_prefix(&root) {
        let mut resolved = root.as_os_str().to_os_string();
        let units = path::path_units(Path::new(&resolved));
        let end = units
            .iter()
            .rposition(|unit| *unit != u16::from(b'/') && *unit != u16::from(b'\\'))
            .map_or(0, |index| index + 1);
        resolved = path::from_wide(&units[..end]);
        resolved.push(r"\wcenter\logs\wcenter.log");
        PathBuf::from(resolved)
    } else {
        root.join("wcenter/logs/wcenter.log")
    };
    Some(resolved)
}

pub trait FileEffect {
    fn create_dir_all(&self, path: &Path) -> std::io::Result<()>;
    fn metadata_len(&self, path: &Path) -> std::io::Result<Option<u64>>;
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()>;
    fn remove_file(&self, path: &Path) -> std::io::Result<()>;
    fn append(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()>;
    fn list(&self, path: &Path) -> std::io::Result<Option<Vec<PathBuf>>>;
}

pub trait RotationLock {
    fn with_lock(&self, operation: &mut dyn FnMut() -> std::io::Result<()>) -> std::io::Result<()>;
}

#[cfg(not(target_os = "windows"))]
struct LocalRotationLock(Mutex<()>);

#[cfg(not(target_os = "windows"))]
impl RotationLock for LocalRotationLock {
    fn with_lock(&self, operation: &mut dyn FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
        let _guard = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        operation()
    }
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
    rotation: Box<dyn RotationLock + Send + Sync>,
}

impl WindowsDiagnostics<StdFileEffect> {
    pub fn from_environment() -> Self {
        Self {
            path: log_path(std::env::var_os("LOCALAPPDATA")),
            files: StdFileEffect,
            now: Arc::new(SystemTime::now),
            format_local_time: Arc::new(format_local_timestamp),
            fallback: Arc::new(stderr_diagnostic),
            rotation: rotation_lock(),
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
        Self::with_effects_and_lock(
            path,
            files,
            now,
            format_local_time,
            fallback,
            rotation_lock(),
        )
    }

    pub fn with_effects_and_lock(
        path: Option<PathBuf>,
        files: F,
        now: TimeSource,
        format_local_time: LocalTimeFormatter,
        fallback: DiagnosticSink,
        rotation: Box<dyn RotationLock + Send + Sync>,
    ) -> Self {
        Self {
            path,
            files,
            now,
            format_local_time,
            fallback,
            rotation,
        }
    }

    pub fn diagnostic(&self, message: &str) {
        let timestamp = (self.format_local_time)((self.now)());
        let entry = format!("[{timestamp}] {message}\n");
        let entry = sanitize_entry(&entry);
        if let Some(path) = &self.path {
            if let Err(error) = self.append(path, entry.as_bytes()) {
                (self.fallback)(&entry);
                (self.fallback)(&format!(
                    "log error: failed to write diagnostics to {}: {error}",
                    path.display()
                ));
            }
        } else {
            (self.fallback)(&entry);
        }
    }

    fn append(&self, path: &Path, entry: &[u8]) -> std::io::Result<()> {
        if !path::is_absolute(path) {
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
        self.rotation.with_lock(&mut || {
            self.files.create_dir_all(parent)?;
            let older = older_path(path);
            let current_len = self.files.metadata_len(path)?.unwrap_or(0);
            if current_len.saturating_add(entry.len() as u64) > LOG_LIMIT {
                if self.files.metadata_len(&older)?.is_some() {
                    self.files.remove_file(&older)?;
                }
                if current_len > 0 {
                    self.files.rename(path, &older)?;
                }
            }
            if self
                .files
                .metadata_len(&older)?
                .is_some_and(|length| length > LOG_LIMIT)
            {
                self.files.remove_file(&older)?;
            }
            remove_extra_archives(&self.files, path)?;
            self.files.append(path, entry)
        })
    }
}

#[cfg(not(target_os = "windows"))]
fn rotation_lock() -> Box<dyn RotationLock + Send + Sync> {
    Box::new(LocalRotationLock(Mutex::new(())))
}

#[cfg(target_os = "windows")]
fn rotation_lock() -> Box<dyn RotationLock + Send + Sync> {
    Box::new(WindowsRotationLock)
}

#[cfg(target_os = "windows")]
struct WindowsRotationLock;

#[cfg(target_os = "windows")]
impl RotationLock for WindowsRotationLock {
    fn with_lock(&self, operation: &mut dyn FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
        use std::ptr;

        use windows_sys::Win32::Foundation::{
            CloseHandle, WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0,
        };
        use windows_sys::Win32::System::Threading::{
            CreateMutexW, INFINITE, ReleaseMutex, WaitForSingleObject,
        };

        let name = "Local\\wcenter-windows-diagnostics-rotation"
            .encode_utf16()
            .chain([0])
            .collect::<Vec<_>>();
        // SAFETY: the name is NUL-terminated UTF-16 and the return handle is checked.
        let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let handle = WindowsMutexHandle(handle);
        // SAFETY: `handle` owns a valid mutex handle.
        let result = unsafe { WaitForSingleObject(handle.0, INFINITE) };
        if result != WAIT_OBJECT_0 && result != WAIT_ABANDONED {
            return Err(if result == WAIT_FAILED {
                std::io::Error::last_os_error()
            } else {
                std::io::Error::other(format!(
                    "unexpected diagnostics rotation wait result: {result}"
                ))
            });
        }
        let result = operation();
        // SAFETY: this thread acquired the mutex with WaitForSingleObject.
        unsafe {
            ReleaseMutex(handle.0);
            CloseHandle(handle.0);
        }
        std::mem::forget(handle);
        result
    }
}

#[cfg(target_os = "windows")]
struct WindowsMutexHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(target_os = "windows")]
impl Drop for WindowsMutexHandle {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the mutex handle.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

fn remove_extra_archives<F: FileEffect>(files: &F, current: &Path) -> std::io::Result<()> {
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
        let Some(name) = entry.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if crate::effects::diagnostics::is_extra_log_archive(file_name, name) {
            files.remove_file(&entry)?;
        }
    }
    Ok(())
}

fn sanitize_entry(entry: &str) -> String {
    let mut sanitized = String::with_capacity(entry.len());
    let body = entry.strip_suffix('\n').unwrap_or(entry);
    for line in body.split('\n') {
        if !sanitized.is_empty() {
            sanitized.push('\\');
            sanitized.push('n');
        }
        sanitized.extend(line.chars().filter(|character| !character.is_control()));
    }
    sanitized.push('\n');
    sanitized
}

fn bounded_error_details(error: &str) -> String {
    const MAX_DETAILS: usize = 512;
    let mut sanitized = error
        .chars()
        .filter(|character| !character.is_control())
        .collect::<Vec<_>>();
    let truncated = sanitized.len() > MAX_DETAILS;
    sanitized.truncate(MAX_DETAILS);
    let mut details = sanitized.into_iter().collect::<String>();
    if truncated {
        details.push_str("...");
    }
    details
}

fn skip_reason_class(reason: &str) -> &str {
    match reason {
        "paused" => "paused",
        "no current window" => "no current window",
        value if value.starts_with("ineligible window=") => value
            .split_once(": ")
            .map_or("ineligible window", |(_, detail)| detail)
            .split(';')
            .next()
            .unwrap_or("ineligible window"),
        _ => "ineligible window",
    }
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
        self.diagnostic(&format!(
            "trigger Ctrl+Alt+C registration failed: {}",
            bounded_error_details(error)
        ));
    }

    fn trigger_succeeded(&self, outcome: crate::application::TriggerOutcome) {
        self.diagnostic(&format!(
            concat!("trigger window={} original=({}, {}, {}, {}) target=({}, {}, {}, {}) ",
                    "display={} work_area={} rect=({}, {}, {}, {}) source={:?} source_fallback={:?} selection_fallback={:?}"),
            outcome.window,
            outcome.original.x,
            outcome.original.y,
            outcome.original.width,
            outcome.original.height,
            outcome.target.x,
            outcome.target.y,
            outcome.target.width,
            outcome.target.height,
            outcome.work_area.candidate.index,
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

    fn trigger_skipped(&self, window: Option<usize>, reason: &str) {
        match window {
            Some(window) => self.diagnostic(&format!(
                "trigger skipped window={window}: {}",
                skip_reason_class(reason)
            )),
            None => self.diagnostic(&format!("trigger skipped: {}", skip_reason_class(reason))),
        }
    }

    fn window_system_warning(&self, message: &str) {
        self.diagnostic(&format!("Windows warning: {message}"));
    }

    fn window_system_error(&self, error: &str) {
        self.diagnostic(&format!("Windows error: {}", bounded_error_details(error)));
    }

    fn control_error(&self, error: &str) {
        self.diagnostic(&format!("control error: {}", bounded_error_details(error)));
    }

    fn tray_error(&self, error: &str) {
        self.diagnostic(&format!("tray error: {}", bounded_error_details(error)));
    }

    fn autostart_error(&self, error: &str) {
        self.diagnostic(&format!(
            "autostart error: {}",
            bounded_error_details(error)
        ));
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

    #[test]
    fn successful_file_logging_does_not_write_to_fallback() {
        let files = MemoryFiles::default();
        let (fallback, messages) = recording_fallback();
        let logger = diagnostics(files, fallback);

        logger.started();
        logger.stopped();

        assert!(
            messages.lock().expect("fallback mutex").is_empty(),
            "successful file records must not be duplicated to stderr"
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

    struct RecordingRotationLock {
        events: Arc<Mutex<Vec<String>>>,
    }

    impl RotationLock for RecordingRotationLock {
        fn with_lock(
            &self,
            operation: &mut dyn FnMut() -> std::io::Result<()>,
        ) -> std::io::Result<()> {
            self.events
                .lock()
                .expect("event mutex")
                .push("acquire".into());
            let result = operation();
            self.events
                .lock()
                .expect("event mutex")
                .push("release".into());
            result
        }
    }

    #[test]
    fn the_cross_process_lock_covers_the_whole_rotation_operation() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let path = PathBuf::from(r"C:\logs\wcenter.log");
        let files = MemoryFiles::default();
        files
            .files
            .lock()
            .expect("file mutex")
            .insert(path.clone(), b"new\n".to_vec());
        let logger = WindowsDiagnostics::with_effects_and_lock(
            Some(path),
            files,
            Arc::new(test_now),
            Arc::new(|_| "2026-12-14 04:34:56".into()),
            Arc::new(|_| {}),
            Box::new(RecordingRotationLock {
                events: Arc::clone(&events),
            }),
        );

        logger.diagnostic("entry");

        assert_eq!(*events.lock().expect("event mutex"), ["acquire", "release"]);
    }

    #[test]
    fn ordinary_writes_preserve_user_backups() {
        let path = std::env::temp_dir().join("wcenter.log");
        let backup = path.with_extension("log.backup");
        let files = MemoryFiles::default();
        files
            .files
            .lock()
            .unwrap()
            .insert(backup.clone(), b"saved".to_vec());
        let logger = WindowsDiagnostics::with_effects(
            Some(path.clone()),
            files,
            Arc::new(test_now),
            Arc::new(|_| "2026-12-14 04:34:56".into()),
            Arc::new(|_| {}),
        );
        logger.diagnostic("entry");
        let files = logger.files.files.lock().unwrap();
        assert!(files.contains_key(&path));
        assert_eq!(files[&backup], b"saved");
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
    fn current_diagnostics_never_exceed_the_limit_after_rotation() {
        let path = PathBuf::from(r"C:\logs\wcenter.log");
        let older = older_path(&path);
        let files = MemoryFiles::default();
        {
            let mut files = files.files.lock().expect("file mutex");
            files.insert(path.clone(), vec![b'x'; LOG_LIMIT as usize]);
            files.insert(older.clone(), b"old\n".to_vec());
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
        assert_eq!(files.get(&path).expect("current log").len(), 28);
        assert_eq!(
            files.get(&older).expect("older log").len(),
            LOG_LIMIT as usize
        );
        assert_eq!(files.len(), 2);
    }

    #[test]
    fn an_empty_current_log_does_not_hide_an_existing_bounded_previous_log() {
        let path = PathBuf::from(r"C:\logs\wcenter.log");
        let older = older_path(&path);
        let files = MemoryFiles::default();
        {
            let mut files = files.files.lock().expect("file mutex");
            files.insert(path.clone(), b"new\n".to_vec());
            files.insert(older.clone(), b"previous\n".to_vec());
        }
        let logger = WindowsDiagnostics::with_effects(
            Some(path),
            files,
            Arc::new(test_now),
            Arc::new(|_| "2026-12-14 04:34:56".into()),
            Arc::new(|_| {}),
        );
        logger
            .files
            .files
            .lock()
            .expect("file mutex")
            .insert(PathBuf::from(r"C:\logs\wcenter.log"), Vec::new());

        logger.diagnostic("entry");

        let files = logger.files.files.lock().expect("file mutex");
        assert_eq!(files.len(), 2);
        assert_eq!(files.get(&older).expect("older log"), b"previous\n");
        assert_eq!(
            files
                .get(&PathBuf::from(r"C:\logs\wcenter.log"))
                .expect("current log")
                .len(),
            28
        );
    }

    #[test]
    fn a_previous_log_at_the_limit_is_retained_without_an_over_limit_sidecar() {
        let path = PathBuf::from(r"C:\logs\wcenter.log");
        let older = older_path(&path);
        let files = MemoryFiles::default();
        files
            .files
            .lock()
            .expect("file mutex")
            .insert(PathBuf::from(r"C:\logs\wcenter.log"), Vec::new());
        files
            .files
            .lock()
            .expect("file mutex")
            .insert(older.clone(), vec![b'x'; LOG_LIMIT as usize]);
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
        assert_eq!(files.len(), 2);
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
    fn a_single_record_larger_than_the_limit_falls_back_instead_of_growing_the_log() {
        let files = MemoryFiles::default();
        let (fallback, messages) = recording_fallback();
        let logger = diagnostics(files, fallback);

        logger.diagnostic(&"x".repeat(LOG_LIMIT as usize));

        let messages = messages.lock().expect("fallback mutex");
        assert_eq!(messages.len(), 2);
        assert!(messages[1].contains("log error: failed to write diagnostics to"));
        assert!(logger.files.files.lock().expect("file mutex").is_empty());
    }

    #[test]
    fn caller_control_characters_cannot_append_extra_diagnostic_records() {
        let files = MemoryFiles::default();
        let (fallback, messages) = recording_fallback();
        let logger = diagnostics(files, fallback);

        logger.window_system_error("failure\n[2026-01-01 00:00:00] forged title");

        assert!(messages.lock().expect("fallback mutex").is_empty());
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
        assert_eq!(
            text,
            "[2026-12-14 04:34:56] Windows error: failure[2026-01-01 00:00:00] forged title\n"
        );
    }

    #[test]
    fn sanitization_preserves_normal_embedded_text() {
        let files = MemoryFiles::default();
        let (fallback, messages) = recording_fallback();
        let logger = diagnostics(files, fallback);

        logger.diagnostic("first\nsecond");

        assert!(messages.lock().expect("fallback mutex").is_empty());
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
        assert_eq!(text, "[2026-12-14 04:34:56] first\\nsecond\n");
    }

    #[test]
    fn records_display_and_work_area_facts_without_window_identity_or_keys() {
        let files = MemoryFiles::default();
        let (fallback, _) = recording_fallback();
        let logger = diagnostics(files, fallback);
        let title = "Budget forecast - private document";
        let skip_identity = "Hidden title=Budget forecast process=confidential-process.exe";

        logger.started();
        logger.trigger_registered();
        logger.trigger_succeeded(outcome());
        logger.trigger_skipped(Some(42), "ineligible window=42: Hidden");
        logger.trigger_skipped(Some(43), skip_identity);
        logger.window_system_warning("work-area fallback");
        logger.control_error("pipe unavailable");
        logger.tray_error("shell unavailable");
        logger.window_system_error("move failed");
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
        let trigger = text
            .lines()
            .find(|line| line.contains("trigger window=42"))
            .unwrap();
        assert!(trigger.contains("display=2") && trigger.contains("work_area=2"));
        for required in [
            "wcenter started",
            "trigger Ctrl+Alt+C registered",
            "trigger window=42",
            "original=(10, 20, 300, 200)",
            "target=(490, 400, 300, 200)",
            "display=2",
            "work_area=2",
            "rect=(0, 0, 1280, 1000)",
            "trigger skipped window=42: Hidden",
            "Windows warning: work-area fallback",
            "Windows error: move failed",
            "control error: ",
            "tray error: ",
            "autostart error: registry denied",
            "wcenter stopped",
        ] {
            assert!(text.contains(required), "missing {required}");
        }
        for forbidden in [skip_identity, "keystroke", title] {
            assert!(!text.contains(forbidden), "privacy leak: {forbidden}");
        }
    }

    #[test]
    fn required_error_classes_keep_bounded_safe_details() {
        let files = MemoryFiles::default();
        let (fallback, _) = recording_fallback();
        let logger = diagnostics(files, fallback);
        let details = "x".repeat(1_024);

        logger.trigger_registration_failed("access denied");
        logger.window_system_warning("work-area fallback");
        logger.window_system_error("move failed");
        logger.control_error("pipe unavailable");
        logger.tray_error("shell unavailable");
        logger.autostart_error("registry denied");
        logger.autostart_error(&details);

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
        for expected in [
            "trigger Ctrl+Alt+C registration failed: access denied",
            "Windows warning: work-area fallback",
            "Windows error: move failed",
            "control error: pipe unavailable",
            "tray error: shell unavailable",
            "autostart error: registry denied",
            "autostart error: ",
            "...",
        ] {
            assert!(text.contains(expected), "missing {expected}");
        }
        assert!(
            text.lines()
                .filter(|line| line.contains("autostart error: "))
                .all(|line| line.len() < 700),
            "error details must be bounded"
        );
    }
}
