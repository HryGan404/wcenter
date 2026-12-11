//! Bounded diagnostics for the resident application.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
thread_local! {
    static FAIL_BOUNDED_TAIL_COPY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FAIL_DIRECTORY_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LEAVE_RECOVERABLE_BACKUP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn set_bounded_tail_copy_failure(enabled: bool) {
    FAIL_BOUNDED_TAIL_COPY.with(|value| value.set(enabled));
}

#[cfg(test)]
fn set_directory_sync_failure(enabled: bool) {
    FAIL_DIRECTORY_SYNC.with(|value| value.set(enabled));
}

#[cfg(test)]
fn set_leave_recoverable_backup(enabled: bool) {
    LEAVE_RECOVERABLE_BACKUP.with(|value| value.set(enabled));
}

#[cfg(test)]
fn bounded_tail_copy_failure() -> bool {
    FAIL_BOUNDED_TAIL_COPY.with(std::cell::Cell::get)
}

#[cfg(test)]
fn directory_sync_failure() -> bool {
    FAIL_DIRECTORY_SYNC.with(std::cell::Cell::get)
}

#[cfg(test)]
fn leave_recoverable_backup() -> bool {
    LEAVE_RECOVERABLE_BACKUP.with(std::cell::Cell::get)
}

pub type DiagnosticSink = Arc<dyn Fn(&str) + Send + Sync>;
pub type Clock = Arc<dyn Fn() -> String + Send + Sync>;

const LOG_LIMIT: u64 = 1_048_576;

pub trait Diagnostics {
    fn diagnostic(&self, _message: &str) {}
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

pub fn log_path() -> Option<PathBuf> {
    resolved_log_path(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"))
}

fn resolved_log_path(
    xdg_state_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    if let Some(state_home) = xdg_state_home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Some(state_home.join("wcenter/wcenter.log"));
    }
    let home = home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())?;
    Some(home.join(".local/state/wcenter/wcenter.log"))
}

pub struct FileDiagnostics {
    path: Option<PathBuf>,
    clock: Clock,
    fallback: DiagnosticSink,
}

impl FileDiagnostics {
    pub fn from_environment() -> Self {
        Self {
            path: resolved_log_path(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME")),
            clock: Arc::new(local_timestamp),
            fallback: Arc::new(stderr_diagnostic),
        }
    }

    pub fn with_clock(path: PathBuf, clock: Clock, fallback: DiagnosticSink) -> Self {
        Self {
            path: Some(path),
            clock,
            fallback,
        }
    }

    pub fn diagnostic(&self, message: &str) {
        static RECOVERY: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = RECOVERY.lock().unwrap_or_else(|poison| poison.into_inner());
        let timestamp = (self.clock)();
        let entry = format!("[{timestamp}] {message}\n");
        let _ = disable_file_size_signal();
        (self.fallback)(&entry);
        let append_result = self.path.as_ref().map_or(Ok(()), |_| self.append(&entry));
        if let (Some(path), Err(error)) = (self.path.as_ref(), append_result) {
            (self.fallback)(&format!(
                "log error: failed to write diagnostics to {}: {error}",
                path.display()
            ));
        }
    }

    fn append(&self, entry: &str) -> std::io::Result<()> {
        let path = self
            .path
            .as_deref()
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "log path is not absolute")
            })?;
        let Some(parent) = path.parent() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "log path has no parent",
            ));
        };
        let Some(file_name) = path.file_name() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "log path has no file name",
            ));
        };
        let parent_dir = open_log_directory(parent)?;
        let lock_name = format!("{}.lock", file_name.to_string_lossy());
        let _lock = open_regular_lock_at(&parent_dir, &lock_name)?;
        let old_name = format!("{}.1", file_name.to_string_lossy());
        restore_backup_at(&parent_dir, &old_name)?;
        let current = open_optional_regular_at(&parent_dir, file_name)?;
        let current_len = match &current {
            Some(file) => file.metadata()?.len(),
            None => 0,
        };
        let should_rotate =
            current_len > LOG_LIMIT || current_len.saturating_add(entry.len() as u64) > LOG_LIMIT;
        if should_rotate {
            replace_with_bounded_tail_at(&parent_dir, file_name, &old_name)?;
            unlink_at(&parent_dir, Path::new(file_name))?;
            parent_dir.sync_all()?;
        }
        remove_additional_archives_at(&parent_dir, file_name)?;
        if entry.len() as u64 > LOG_LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "log entry exceeds the file size limit",
            ));
        }
        drop(current);
        let mut file = open_regular_append_at(&parent_dir, file_name, true)?;
        file.write_all(entry.as_bytes())?;
        file.sync_all()?;
        ensure_bounded_files_at(&parent_dir, file_name)?;
        Ok(())
    }
}

fn open_log_directory(path: &Path) -> std::io::Result<File> {
    let mut directory = open_directory_at(libc::AT_FDCWD, c_path(Path::new("/"))?.as_ptr())?;
    for component in path.components() {
        let std::path::Component::Normal(component) = component else {
            continue;
        };
        let component = c_path(Path::new(component))?;
        if unsafe { libc::mkdirat(directory.as_raw_fd(), component.as_ptr(), 0o700) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
        directory = open_directory_at(directory.as_raw_fd(), component.as_ptr())?;
    }
    Ok(directory)
}

fn open_directory_at(dirfd: libc::c_int, name: *const libc::c_char) -> std::io::Result<File> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let fd = unsafe { libc::openat(dirfd, name, flags) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn c_path(path: &Path) -> std::io::Result<std::ffi::CString> {
    std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL"))
}

fn open_regular_append_at(
    directory: &File,
    file_name: &std::ffi::OsStr,
    create: bool,
) -> std::io::Result<File> {
    let name = c_path(Path::new(file_name))?;
    let mut flags = libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_APPEND;
    flags |= if create {
        libc::O_CREAT | libc::O_RDWR
    } else {
        libc::O_RDONLY
    };
    let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags, 0o600) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata()?;
    if !metadata.file_type().is_file() || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "log path is not a regular file owned by this user",
        ));
    }
    Ok(file)
}

fn open_optional_regular_at(
    directory: &File,
    file_name: &std::ffi::OsStr,
) -> std::io::Result<Option<File>> {
    match open_regular_append_at(directory, file_name, false) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn open_regular_create_at(directory: &File, file_name: &std::ffi::OsStr) -> std::io::Result<File> {
    let name = c_path(Path::new(file_name))?;
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags, 0o600) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata()?;
    if !metadata.file_type().is_file() || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "temporary log path is not a regular file owned by this user",
        ));
    }
    Ok(file)
}

fn open_regular_lock_at(directory: &File, file_name: &str) -> std::io::Result<File> {
    let name = c_path(Path::new(file_name))?;
    let flags =
        libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags, 0o600) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata()?;
    if !metadata.file_type().is_file() || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "lock path is not a regular file owned by this user",
        ));
    }
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(file)
}

fn replace_with_bounded_tail_at(
    directory: &File,
    source_name: &std::ffi::OsStr,
    destination_name: &str,
) -> std::io::Result<()> {
    let temporary_name = format!(
        "{}.tmp.{}.{}",
        destination_name,
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    );
    let backup_name = format!(
        "{}.backup.{}.{}",
        destination_name,
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    );
    let result = (|| {
        let limit = bounded_tail_limit()?;
        if limit == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "log file size limit is zero",
            ));
        }
        let mut input = open_regular_append_at(directory, source_name, false)?;
        let len = input.metadata()?.len();
        input.seek(SeekFrom::Start(len.saturating_sub(limit)))?;
        #[cfg(test)]
        if bounded_tail_copy_failure() {
            return Err(std::io::Error::other("injected bounded tail copy failure"));
        }
        let mut output = open_regular_create_at(directory, temporary_name.as_ref())?;
        std::io::copy(&mut input.take(limit), &mut output)?;
        output.sync_all()?;
        drop(output);
        let temporary = c_path(Path::new(&temporary_name))?;
        let destination = c_path(Path::new(destination_name))?;
        let backup = c_path(Path::new(&backup_name))?;
        let backed_up = match rename_at(directory, &destination, &backup) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        if let Err(error) = rename_at(directory, &temporary, &destination) {
            if backed_up {
                let _ = rename_at(directory, &backup, &destination);
            }
            return Err(error);
        }
        #[cfg(test)]
        if directory_sync_failure() {
            let _ = unlink_at(directory, Path::new(destination_name));
            if backed_up && !leave_recoverable_backup() {
                let _ = rename_at(directory, &backup, &destination);
            }
            return Err(std::io::Error::other(
                "injected directory sync failure after replacement",
            ));
        }
        if let Err(error) = directory.sync_all() {
            let _ = unlink_at(directory, Path::new(destination_name));
            if backed_up {
                let _ = rename_at(directory, &backup, &destination);
            }
            return Err(error);
        }
        if backed_up {
            unlink_at(directory, Path::new(&backup_name))?;
            directory.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = unlink_at(directory, Path::new(&temporary_name));
    }
    result
}

fn rename_at(directory: &File, from: &std::ffi::CStr, to: &std::ffi::CStr) -> std::io::Result<()> {
    if unsafe {
        libc::renameat(
            directory.as_raw_fd(),
            from.as_ptr(),
            directory.as_raw_fd(),
            to.as_ptr(),
        )
    } == 0
    {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn unlink_at(directory: &File, name: &Path) -> std::io::Result<()> {
    let name = c_path(name)?;
    if unsafe { libc::unlinkat(directory.as_raw_fd(), name.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn bounded_tail_limit() -> std::io::Result<u64> {
    let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
    if unsafe { libc::getrlimit(libc::RLIMIT_FSIZE, limit.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let limit = unsafe { limit.assume_init() }.rlim_cur;
    Ok(LOG_LIMIT.min(limit))
}

fn restore_backup_at(directory: &File, older_name: &str) -> std::io::Result<()> {
    let pattern = format!("{older_name}.backup.");
    let mut candidates = fs::read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd()))?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&pattern))
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(fs::DirEntry::file_name);
    for entry in candidates {
        let backup_name = entry.file_name();
        let backup = c_path(Path::new(&backup_name))?;
        if open_regular_append_at(directory, older_name.as_ref(), false).is_ok() {
            unlink_at(directory, Path::new(&backup_name))?;
        } else {
            let older = c_path(Path::new(older_name))?;
            rename_at(directory, &backup, &older)?;
            directory.sync_all()?;
        }
    }
    Ok(())
}

fn remove_additional_archives_at(
    directory: &File,
    current_name: &std::ffi::OsStr,
) -> std::io::Result<()> {
    let current_name = current_name.to_string_lossy();
    let older_name = format!("{current_name}.1");
    let lock_name = format!("{current_name}.lock");
    let archive_prefix = format!("{current_name}.");
    let entries = fs::read_dir(format!("/proc/self/fd/{}", directory.as_raw_fd()))?;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if (name.starts_with(&archive_prefix) || name == format!("{current_name}.current"))
            && name != older_name
            && name != lock_name
            && !entry.file_type()?.is_dir()
        {
            unlink_at(directory, Path::new(name))?;
        }
    }
    Ok(())
}

fn ensure_bounded_files_at(
    directory: &File,
    current_name: &std::ffi::OsStr,
) -> std::io::Result<()> {
    remove_additional_archives_at(directory, current_name)?;
    let older_name = format!("{}.1", current_name.to_string_lossy());
    for name in [current_name, std::ffi::OsStr::new(&older_name)] {
        if let Ok(file) = open_regular_append_at(directory, name, false) {
            if file.metadata()?.len() > LOG_LIMIT {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "log file exceeds the size limit",
                ));
            }
        }
    }
    Ok(())
}

impl Diagnostics for FileDiagnostics {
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

pub fn stderr_diagnostic(message: &str) {
    let mut stderr = std::io::stderr().lock();
    let _ = writeln!(stderr, "{message}");
}

fn disable_file_size_signal() -> std::io::Result<()> {
    if unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) } == libc::SIG_ERR {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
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
            Some(PathBuf::from("/tmp/wcenter-state-test/wcenter/wcenter.log"))
        );
        match old {
            Some(value) => unsafe { std::env::set_var("XDG_STATE_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_STATE_HOME") },
        }
    }

    #[test]
    fn an_empty_xdg_state_home_falls_back_to_an_absolute_home() {
        assert_eq!(
            resolved_log_path(
                Some(std::ffi::OsString::from("")),
                Some(std::ffi::OsString::from("/home/alice")),
            ),
            Some(PathBuf::from(
                "/home/alice/.local/state/wcenter/wcenter.log"
            ))
        );
    }

    #[test]
    fn missing_or_relative_home_never_produces_a_relative_log_path() {
        for home in [None, Some(""), Some("."), Some("relative/home")] {
            assert_eq!(
                resolved_log_path(
                    Some(std::ffi::OsString::from("")),
                    home.map(std::ffi::OsString::from),
                ),
                None
            );
        }
    }

    #[test]
    fn a_relative_xdg_state_home_falls_back_to_absolute_home() {
        assert_eq!(
            resolved_log_path(
                Some(std::ffi::OsString::from("relative/state")),
                Some(std::ffi::OsString::from("/home/alice")),
            ),
            Some(PathBuf::from(
                "/home/alice/.local/state/wcenter/wcenter.log"
            ))
        );
    }

    #[test]
    fn missing_home_with_relative_xdg_never_writes_relative_paths() {
        assert_eq!(
            resolved_log_path(Some(std::ffi::OsString::from("relative/state")), None,),
            None
        );
    }

    #[test]
    fn a_relative_injected_log_path_is_rejected_without_creating_files() {
        let directory = TemporaryDirectory::new("no-state-root");
        let relative_marker = PathBuf::from(".local/state/wcenter/wcenter.log");
        let (fallback, messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            relative_marker.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        logger.diagnostic("centering continued");

        assert_eq!(
            *messages.lock().expect("fallback messages"),
            vec![
                "[2026-01-02 03:04:05] centering continued\n".to_owned(),
                "log error: failed to write diagnostics to .local/state/wcenter/wcenter.log: log path is not absolute".to_owned()
            ]
        );
        assert!(
            !directory.0.join(&relative_marker).exists(),
            "an injected relative path must not be written"
        );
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
            vec!["[2026-01-02 03:04:05] boundary one\n".to_owned()]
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
            vec![
                "[2026-01-02 03:04:05] boundary one\n".to_owned(),
                "[2026-01-02 03:04:05] boundary two\n".to_owned()
            ]
        );
    }

    #[test]
    fn final_newline_counts_toward_the_rotation_boundary() {
        let directory = TemporaryDirectory::new("newline-boundary");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        let rendered = "[2026-01-02 03:04:05] boundary\n";
        let preexisting_len = LOG_LIMIT as usize - rendered.len() + 1;
        fs::write(&path, vec![b'p'; preexisting_len]).expect("fill current one byte short");
        fs::write(&old_path, b"stale").expect("write stale older log");
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            recording_fallback().0,
        );

        logger.diagnostic("boundary");

        let current = fs::read(&path).expect("current remains");
        let old = fs::read(&old_path).expect("older remains");
        assert_eq!(current, rendered.as_bytes());
        assert_eq!(old.len(), preexisting_len);
        assert!(current.len() as u64 <= LOG_LIMIT);
        assert!(old.len() as u64 <= LOG_LIMIT);
    }

    #[test]
    fn a_record_including_newline_at_the_limit_is_written_without_rotation() {
        let directory = TemporaryDirectory::new("record-at-limit");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        let prefix = "[2026-01-02 03:04:05] ";
        let payload = "x".repeat(LOG_LIMIT as usize - prefix.len() - 1);
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            recording_fallback().0,
        );

        logger.diagnostic(&payload);

        assert_eq!(
            fs::metadata(&path).expect("current file exists").len(),
            LOG_LIMIT
        );
        assert!(!old_path.exists());
    }

    #[test]
    fn a_record_including_newline_over_the_limit_is_not_written() {
        let directory = TemporaryDirectory::new("record-over-limit");
        let path = directory.0.join("wcenter.log");
        let prefix = "[2026-01-02 03:04:05] ";
        let payload = "x".repeat(LOG_LIMIT as usize - prefix.len());
        let (fallback, messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        logger.diagnostic(&payload);

        assert!(!path.exists());
        assert_eq!(
            messages.lock().expect("fallback messages").len(),
            2,
            "oversized records still use stderr and report the file failure"
        );
    }

    #[test]
    fn fifo_log_path_falls_back_without_waiting_for_a_reader() {
        use std::os::unix::ffi::OsStrExt;

        let directory = TemporaryDirectory::new("fifo");
        let path = directory.0.join("wcenter.log");
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).expect("FIFO path NUL");
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        let (fallback, messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path,
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );
        let started = std::time::Instant::now();

        logger.diagnostic("fifo fallback");

        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "FIFO logging must not block"
        );
        assert_eq!(
            messages.lock().expect("fallback messages").len(),
            2,
            "the formatted record and file failure must reach stderr"
        );
        let errors = messages.lock().expect("fallback messages");
        assert!(
            errors[1].contains("failed to write diagnostics to")
                && errors[1].contains("not a regular file owned by this user"),
            "FIFO failure details were lost: {}",
            errors[1]
        );
    }

    #[test]
    fn symlink_log_path_falls_back_without_touching_the_target() {
        use std::os::unix::fs::symlink;

        let directory = TemporaryDirectory::new("symlink");
        let target = directory.0.join("target");
        let path = directory.0.join("wcenter.log");
        fs::write(&target, b"sentinel").expect("write symlink target");
        symlink(&target, &path).expect("create log symlink");
        let (fallback, messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path,
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        logger.diagnostic("symlink fallback");

        assert_eq!(fs::read(&target).expect("target remains"), b"sentinel");
        assert_eq!(messages.lock().expect("fallback messages").len(), 2);
        let errors = messages.lock().expect("fallback messages");
        assert!(
            errors[1].contains("failed to write diagnostics to")
                && errors[1].contains("Too many levels of symbolic links"),
            "symlink failure details were lost: {}",
            errors[1]
        );
    }

    #[test]
    fn symlink_older_log_is_not_followed_during_rotation() {
        use std::os::unix::fs::symlink;

        let directory = TemporaryDirectory::new("older-symlink");
        let target = directory.0.join("target");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        fs::write(&path, vec![b'c'; LOG_LIMIT as usize]).expect("fill current");
        fs::write(&target, b"sentinel").expect("write target");
        symlink(&target, &old_path).expect("link older log");
        let (fallback, _messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path,
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        logger.diagnostic("rotate");

        assert_eq!(fs::read(&target).expect("target unchanged"), b"sentinel");
    }

    #[test]
    fn symlink_lock_path_cannot_block_logging_or_mutate_target() {
        use std::os::unix::fs::symlink;

        let directory = TemporaryDirectory::new("lock-symlink");
        let target = directory.0.join("target");
        let path = directory.0.join("wcenter.log");
        let lock_path = directory.0.join("wcenter.log.lock");
        fs::write(&target, b"sentinel").expect("write lock target");
        symlink(&target, &lock_path).expect("link lock file");
        let (fallback, messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path,
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        logger.diagnostic("lock symlink");

        assert_eq!(
            fs::read(&target).expect("lock target unchanged"),
            b"sentinel"
        );
        assert_eq!(messages.lock().expect("fallback messages").len(), 2);
        let errors = messages.lock().expect("fallback messages");
        assert!(
            errors[1].contains("failed to write diagnostics to")
                && errors[1].contains("Too many levels of symbolic links"),
            "lock symlink failure details were lost: {}",
            errors[1]
        );
    }

    #[test]
    fn a_contended_lock_fails_without_waiting_or_appending() {
        use std::os::fd::AsRawFd;

        let directory = TemporaryDirectory::new("lock-contention");
        let path = directory.0.join("wcenter.log");
        let directory = open_log_directory(&directory.0).expect("open log directory");
        let lock = open_regular_lock_at(&directory, "wcenter.log.lock").expect("create lock file");
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
        let (fallback, messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );
        let started = std::time::Instant::now();

        logger.diagnostic("lock fallback");

        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert!(!path.exists(), "a contended lock must not append");
        assert_eq!(messages.lock().expect("fallback messages").len(), 2);
    }

    #[test]
    fn rotated_current_is_recreated_with_regular_file_guards() {
        let directory = TemporaryDirectory::new("recreate-current");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        fs::write(&path, vec![b'c'; LOG_LIMIT as usize]).expect("fill current");
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            recording_fallback().0,
        );

        logger.diagnostic("new current");

        let metadata = fs::metadata(&path).expect("recreated current");
        assert!(metadata.file_type().is_file());
        assert!(metadata.len() <= LOG_LIMIT);
        assert!(fs::metadata(&old_path).expect("older file").len() <= LOG_LIMIT);
    }

    #[test]
    fn cleanup_keeps_the_advisory_lock_file() {
        let directory = TemporaryDirectory::new("keep-lock");
        let path = directory.0.join("wcenter.log");
        let lock_path = directory.0.join("wcenter.log.lock");
        let logger = FileDiagnostics::with_clock(
            path,
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            recording_fallback().0,
        );

        logger.diagnostic("entry");

        assert!(
            lock_path.is_file(),
            "the lock file must not be cleanup input"
        );
    }

    #[test]
    fn oversized_existing_current_and_extra_archives_are_bounded_before_and_after_a_write() {
        const LIMIT: usize = 1_048_576;
        let directory = TemporaryDirectory::new("preexisting-oversized");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        let extra_path = directory.0.join("wcenter.log.2");
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            recording_fallback().0,
        );
        let mut current = vec![b'c'; LIMIT * 2];
        current[LIMIT..].fill(b'n');
        fs::write(&path, &current).expect("write oversized current log");
        fs::write(&old_path, vec![b'o'; LIMIT + 10]).expect("write oversized older log");
        fs::write(&extra_path, "extra archive").expect("write extra archive");

        logger.diagnostic("recovered");

        let old = fs::read(&old_path).expect("read bounded older log");
        let current = fs::read(&path).expect("read bounded current log");
        assert_eq!(old.len(), LIMIT);
        assert_eq!(old.first(), Some(&b'n'));
        assert_eq!(current, b"[2026-01-02 03:04:05] recovered\n");
        assert!(!extra_path.exists());
        assert_eq!(
            fs::read_dir(&directory.0)
                .expect("read diagnostics directory")
                .filter_map(Result::ok)
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("wcenter.log.")
                        && !entry.file_name().to_string_lossy().ends_with(".lock")
                })
                .count(),
            1
        );
    }

    #[test]
    fn exact_boundary_files_remain_unchanged() {
        const LIMIT: usize = 1_048_576;
        let directory = TemporaryDirectory::new("exact-boundary-invariants");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        let entry = "[2026-01-02 03:04:05] entry\n";
        fs::write(&path, vec![b'c'; LIMIT - entry.len()]).expect("fill current to boundary");
        fs::write(&old_path, vec![b'o'; LIMIT]).expect("fill older to boundary");
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            recording_fallback().0,
        );

        logger.diagnostic("entry");

        assert_eq!(
            fs::metadata(&path).expect("current exists").len(),
            LIMIT as u64
        );
        assert_eq!(
            fs::metadata(&old_path).expect("older exists").len(),
            LIMIT as u64
        );
        assert!(
            fs::read(&path)
                .expect("current bytes")
                .ends_with(entry.as_bytes())
        );
    }

    #[test]
    fn extra_archives_are_removed_without_rotating_current() {
        let directory = TemporaryDirectory::new("extra-archives");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        let extra_paths = [
            directory.0.join("wcenter.log.2"),
            directory.0.join("wcenter.log.3"),
        ];
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            recording_fallback().0,
        );
        fs::write(&path, "current\n").expect("write current log");
        fs::write(&old_path, "older\n").expect("write older log");
        for extra in &extra_paths {
            fs::write(extra, "extra\n").expect("write extra archive");
        }

        logger.diagnostic("entry");

        assert_eq!(
            fs::read(&path).expect("read current"),
            b"current\n[2026-01-02 03:04:05] entry\n"
        );
        assert_eq!(fs::read(&old_path).expect("read older"), b"older\n");
        assert!(extra_paths.iter().all(|path| !path.exists()));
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
                "[2026-01-02 03:04:05] centering continued\n".to_owned(),
                format!(
                    "log error: failed to write diagnostics to {}: {}",
                    blocked_parent.join("wcenter.log").display(),
                    "Not a directory (os error 20)"
                )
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
        let oversized = format!("x{}", "x".repeat(LOG_LIMIT as usize));
        logger.diagnostic(&oversized);

        assert!(
            !path.exists(),
            "an entry larger than the limit must not be written"
        );
        assert_eq!(
            *messages.lock().expect("fallback messages"),
            vec![
                format!("[2026-01-02 03:04:05] {oversized}\n"),
                format!(
                    "log error: failed to write diagnostics to {}: No such file or directory (os error 2)",
                    path.display()
                )
            ]
        );
    }

    #[test]
    fn an_oversized_existing_current_is_bounded_even_if_the_new_entry_cannot_be_written() {
        const LIMIT: usize = 1_048_576;
        let directory = TemporaryDirectory::new("bounded-failure");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        fs::write(&path, vec![b'x'; LIMIT + 1]).expect("write oversized current");
        let (fallback, _messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        logger.diagnostic(&"x".repeat(LIMIT));

        assert!(
            fs::metadata(&path).map_or(true, |metadata| metadata.len() <= LIMIT as u64),
            "current must not remain over the limit"
        );
        assert_eq!(
            fs::metadata(&old_path).expect("older file exists").len(),
            LIMIT as u64
        );
        let older = fs::read(&old_path).expect("read bounded older file");
        assert_eq!(older.first(), Some(&b'x'));
    }

    #[test]
    fn bounded_tail_copy_failure_leaves_source_older_and_extra_files_intact() {
        let directory = TemporaryDirectory::new("copy-failure");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        let extra_path = directory.0.join("wcenter.log.2");
        fs::write(&path, vec![b'c'; LOG_LIMIT as usize + 1]).expect("write current");
        fs::write(&old_path, b"older-sentinel\n").expect("write older");
        fs::write(&extra_path, b"extra").expect("write extra");
        let (fallback, _messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        set_bounded_tail_copy_failure(true);
        let _ = logger.append("[2026-01-02 03:04:05] entry\n");
        set_bounded_tail_copy_failure(false);

        assert!(fs::read(&path).is_ok(), "current source must survive");
        assert_eq!(
            fs::read(&old_path).expect("older survives"),
            b"older-sentinel\n"
        );
        assert_eq!(
            fs::read(&extra_path).expect("extra survives failure"),
            b"extra"
        );
        assert!(
            fs::read_dir(&directory.0)
                .expect("read directory")
                .filter_map(Result::ok)
                .all(|entry| !entry.file_name().to_string_lossy().contains(".tmp."))
        );
        assert!(
            fs::read_dir(&directory.0)
                .expect("read directory")
                .filter_map(Result::ok)
                .all(|entry| !entry.file_name().to_string_lossy().contains(".backup."))
        );
    }

    #[test]
    fn bounded_tail_directory_sync_failure_keeps_new_older_and_source_files() {
        let directory = TemporaryDirectory::new("directory-sync-failure");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        let extra_path = directory.0.join("wcenter.log.2");
        fs::write(&path, vec![b'c'; LOG_LIMIT as usize + 1]).expect("write current");
        fs::write(&old_path, b"older-sentinel\n").expect("write older");
        fs::write(&extra_path, b"extra").expect("write extra");
        let (fallback, _messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        set_directory_sync_failure(true);
        let _ = logger.append("[2026-01-02 03:04:05] entry\n");
        set_directory_sync_failure(false);

        assert_eq!(
            fs::metadata(&path).expect("current metadata").len(),
            LOG_LIMIT + 1,
            "the original current remains when replacement recovery fails"
        );
        assert_eq!(
            fs::metadata(&old_path).expect("older metadata").len(),
            15,
            "the original older sentinel is restored"
        );
        assert_eq!(
            fs::read(&extra_path).expect("extra survives failure"),
            b"extra"
        );
        assert!(
            fs::read_dir(&directory.0)
                .expect("read directory")
                .filter_map(Result::ok)
                .all(|entry| !entry.file_name().to_string_lossy().contains(".tmp."))
        );
        assert!(
            fs::read_dir(&directory.0)
                .expect("read directory")
                .filter_map(Result::ok)
                .all(|entry| !entry.file_name().to_string_lossy().contains(".backup."))
        );
    }

    #[test]
    fn failed_old_file_restore_is_available_but_does_not_replace_newer_current_tail() {
        let directory = TemporaryDirectory::new("restore-failure");
        let path = directory.0.join("wcenter.log");
        let old_path = directory.0.join("wcenter.log.1");
        fs::write(&path, vec![b'c'; LOG_LIMIT as usize + 1]).expect("write current");
        fs::write(&old_path, b"older-sentinel\n").expect("write older");
        let (fallback, _messages) = recording_fallback();
        let logger = FileDiagnostics::with_clock(
            path.clone(),
            Arc::new(|| "2026-01-02 03:04:05".to_owned()),
            fallback,
        );

        set_directory_sync_failure(true);
        set_leave_recoverable_backup(true);
        let _ = logger.append("[2026-01-02 03:04:05] entry\n");
        set_directory_sync_failure(false);
        set_leave_recoverable_backup(true);
        assert!(
            !old_path.exists(),
            "old .1 is absent while its original contents are in backup"
        );

        assert_eq!(
            fs::metadata(&path).expect("current survives").len(),
            LOG_LIMIT + 1
        );
        let backups = fs::read_dir(&directory.0)
            .expect("read directory")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("wcenter.log.1.backup.")
            })
            .collect::<Vec<_>>();
        assert_eq!(
            backups.len(),
            1,
            "the original older file must remain recoverable"
        );
        assert_eq!(
            fs::read(backups[0].path()).expect("read backup"),
            b"older-sentinel\n"
        );

        set_leave_recoverable_backup(false);
        let _ = logger.append("[2026-01-02 03:04:05] retry\n");
        let old = fs::read(&old_path).expect("older restored on the next call");
        assert!(
            old.len() <= LOG_LIMIT as usize,
            "older log must stay bounded after recovery, got {}",
            old.len()
        );
        assert!(
            fs::read_dir(&directory.0)
                .expect("read directory")
                .filter_map(Result::ok)
                .all(|entry| !entry.file_name().to_string_lossy().contains(".backup.")),
            "recoverable backups are consumed after restoration"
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
