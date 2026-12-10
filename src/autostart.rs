//! Desktop-session autostart effect port.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    collections::HashSet,
    ffi::{CString, OsString},
};

pub const MANAGED_MARKER: &str = "X-Wcenter-Managed=true";
static TEMP_FILE_ID: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    static BEFORE_EXCHANGE: ExchangeHook =
        const { std::cell::RefCell::new(None) };
    static BEFORE_RESTORE: ExchangeHook =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
type ExchangeHook = std::cell::RefCell<Option<Box<dyn FnOnce()>>>;

#[cfg(test)]
fn set_before_exchange(hook: impl FnOnce() + 'static) {
    BEFORE_EXCHANGE.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

#[cfg(test)]
fn run_before_exchange() {
    let callback = BEFORE_EXCHANGE.with(|slot| slot.borrow_mut().take());
    if let Some(callback) = callback {
        callback();
    }
}

#[cfg(test)]
fn set_before_restore(hook: impl FnOnce() + 'static) {
    BEFORE_RESTORE.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

#[cfg(test)]
fn run_before_restore() {
    let callback = BEFORE_RESTORE.with(|slot| slot.borrow_mut().take());
    if let Some(callback) = callback {
        callback();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileIdentity {
    _device: u64,
    _inode: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum AutostartError {
    #[error("cannot determine the XDG autostart path: {0}")]
    Environment(String),
    #[error("cannot determine the current executable path: {0}")]
    CurrentExecutable(#[source] io::Error),
    #[error("current executable is not a regular file: {}", .0.display())]
    ExecutableNotRegularFile(PathBuf),
    #[error("current executable is not executable: {}", .0.display())]
    ExecutableNotExecutable(PathBuf),
    #[error("current executable path is not absolute: {}", .0.display())]
    ExecutableNotAbsolute(PathBuf),
    #[error("current executable path is not valid UTF-8")]
    ExecutableNotUtf8,
    #[error("current executable path cannot be represented in a Desktop Entry")]
    ExecutableUnrepresentable,
    #[error("autostart entry already exists and is not managed by wcenter: {}", .0.display())]
    Unmanaged(PathBuf),
    #[error("autostart entry is not a regular file: {}", .0.display())]
    NonRegular(PathBuf),
    #[error("cannot {operation} autostart entry {}: {source}", path.display())]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// File effects used by the application service. The service does not retain
/// an Autostart intent separate from the actual managed entry.
pub trait Autostart {
    fn status(&self) -> Result<bool, AutostartError>;
    fn enable(&self) -> Result<(), AutostartError>;
    fn disable(&self) -> Result<(), AutostartError>;
}

pub struct XdgAutostart {
    entry_path: Result<PathBuf, String>,
    executable: Result<PathBuf, String>,
    mutation_lock: Mutex<()>,
}

impl XdgAutostart {
    pub fn from_environment() -> Self {
        Self {
            entry_path: fixed_entry_path().map_err(|error| error.to_string()),
            executable: std::env::current_exe()
                .and_then(std::fs::canonicalize)
                .map_err(|error| error.to_string()),
            mutation_lock: Mutex::new(()),
        }
    }

    pub fn from_parts(entry_path: PathBuf, executable: PathBuf) -> Self {
        Self {
            entry_path: Ok(entry_path),
            executable: Ok(executable),
            mutation_lock: Mutex::new(()),
        }
    }

    #[cfg(test)]
    fn for_test(entry_path: PathBuf, executable: PathBuf) -> Self {
        Self::from_parts(entry_path, executable)
    }
}

impl Autostart for XdgAutostart {
    fn status(&self) -> Result<bool, AutostartError> {
        match read_entry(self.entry_path()?) {
            Ok(Some(contents)) => Ok(parse_managed_entry(&contents).is_some()),
            Ok(None) | Err(AutostartError::NonRegular(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn enable(&self) -> Result<(), AutostartError> {
        let _guard = self
            .mutation_lock
            .lock()
            .expect("autostart mutation mutex poisoned");
        let executable = self
            .executable
            .as_ref()
            .map_err(|message| AutostartError::Environment(message.clone()))?;
        let entry = desktop_entry(executable)?;
        let metadata = fs::metadata(executable).map_err(|source| AutostartError::Io {
            operation: "inspect executable",
            path: executable.to_path_buf(),
            source,
        })?;
        if !metadata.is_file() {
            return Err(AutostartError::ExecutableNotRegularFile(executable.clone()));
        }
        if !is_executable(&metadata) {
            return Err(AutostartError::ExecutableNotExecutable(executable.clone()));
        }
        if !executable.is_absolute() {
            return Err(AutostartError::ExecutableNotAbsolute(executable.clone()));
        }
        let entry_path = self.entry_path()?;
        match read_entry(entry_path)? {
            Some(contents) if parse_managed_entry(&contents).is_none() => {
                return Err(AutostartError::Unmanaged(entry_path.to_path_buf()));
            }
            _ => {}
        }
        let parent = entry_path
            .parent()
            .ok_or_else(|| AutostartError::Environment("autostart path has no parent".into()))?;
        fs::create_dir_all(parent).map_err(|source| AutostartError::Io {
            operation: "create directory",
            path: parent.to_path_buf(),
            source,
        })?;
        write_and_replace(entry_path, &entry).map_err(|source| {
            if source.kind() == io::ErrorKind::AlreadyExists {
                AutostartError::Unmanaged(entry_path.to_path_buf())
            } else {
                AutostartError::Io {
                    operation: "write",
                    path: entry_path.to_path_buf(),
                    source,
                }
            }
        })
    }

    fn disable(&self) -> Result<(), AutostartError> {
        let _guard = self
            .mutation_lock
            .lock()
            .expect("autostart mutation mutex poisoned");
        let entry_path = self.entry_path()?;
        match read_entry(entry_path)? {
            None => Ok(()),
            Some(contents) if parse_managed_entry(&contents).is_none() => {
                Err(AutostartError::Unmanaged(entry_path.to_path_buf()))
            }
            Some(_) => remove_managed(entry_path).map_err(|source| {
                if source.kind() == io::ErrorKind::AlreadyExists {
                    AutostartError::Unmanaged(entry_path.to_path_buf())
                } else {
                    AutostartError::Io {
                        operation: "remove",
                        path: entry_path.to_path_buf(),
                        source,
                    }
                }
            }),
        }
    }
}

impl XdgAutostart {
    fn entry_path(&self) -> Result<&Path, AutostartError> {
        self.entry_path
            .as_deref()
            .map_err(|message| AutostartError::Environment(message.clone()))
    }
}

fn desktop_entry(executable: &Path) -> Result<String, AutostartError> {
    let executable = executable
        .to_str()
        .ok_or(AutostartError::ExecutableNotUtf8)?;
    if executable.contains('\0') {
        return Err(AutostartError::ExecutableUnrepresentable);
    }
    if executable.chars().any(char::is_control) {
        return Err(AutostartError::ExecutableUnrepresentable);
    }
    let exec = if executable.contains('%') {
        let fragments = executable
            .split('%')
            .map(quote_shell_word)
            .collect::<Vec<_>>()
            .join("\"$percent\"");
        let script = format!("percent=$(printf '\\045'); exec {fragments}");
        format!("/bin/sh -c {}", encode_desktop_value(&quote_exec(&script)))
    } else {
        encode_desktop_value(&quote_exec(executable))
    };
    Ok(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=wcenter\n\
         Exec={}\n\
         Terminal=false\n\
         {MANAGED_MARKER}\n",
        exec
    ))
}

fn quote_exec(value: &str) -> String {
    let mut result = String::with_capacity(value.len() + 2);
    result.push('"');
    for character in value.chars() {
        match character {
            '\\' => result.push_str("\\\\"),
            '"' => result.push_str("\\\""),
            '`' => result.push_str("\\`"),
            '$' => result.push_str("\\$"),
            '%' => result.push_str("%%"),
            other => result.push(other),
        }
    }
    result.push('"');
    result
}

fn encode_desktop_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => encoded.push_str("\\\\"),
            '\n' => encoded.push_str("\\n"),
            '\t' => encoded.push_str("\\t"),
            '\r' => encoded.push_str("\\r"),
            other => encoded.push(other),
        }
    }
    encoded
}

fn quote_shell_word(value: &str) -> String {
    let mut result = String::from("'");
    for character in value.chars() {
        if character == '\'' {
            result.push_str("'\\''");
        } else {
            result.push(character);
        }
    }
    result.push('\'');
    result
}

fn unique_temporary_path(parent: &Path) -> PathBuf {
    let id = TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".wcenter.desktop.{}.{id}.tmp", std::process::id()))
}

fn write_and_replace(destination: &Path, contents: &str) -> io::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    let temporary = unique_temporary_path(parent);
    let result = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        match fs::symlink_metadata(destination) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                rename_noreplace(&temporary, destination)
            }
            Err(error) => Err(error),
            Ok(_) => replace_with_verified_exchange(&temporary, destination),
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn replace_with_verified_exchange(temporary: &Path, destination: &Path) -> io::Result<()> {
    let replacement_identity = file_identity(temporary)?;
    #[cfg(test)]
    run_before_exchange();
    if let Err(error) = rename_exchange(temporary, destination) {
        let _ = remove_if_identity(temporary, replacement_identity);
        return Err(error);
    }
    let old_contents = match read_nofollow(temporary) {
        Ok(contents) => contents,
        Err(error) => {
            return rollback_exchange(temporary, destination, replacement_identity, error);
        }
    };
    if parse_managed_entry(&old_contents).is_none() {
        let error = io::Error::new(
            io::ErrorKind::AlreadyExists,
            "autostart entry changed to an unmanaged file",
        );
        return rollback_exchange(temporary, destination, replacement_identity, error);
    }
    if let Err(error) = fs::remove_file(temporary) {
        let _ = rename_exchange(temporary, destination);
        return Err(error);
    }
    sync_parent(destination)
}

fn rollback_exchange(
    temporary: &Path,
    destination: &Path,
    temporary_identity: FileIdentity,
    original_error: io::Error,
) -> io::Result<()> {
    match rename_exchange(temporary, destination) {
        Ok(()) => match remove_if_identity(temporary, temporary_identity) {
            Ok(_) => Err(original_error),
            Err(cleanup_error) => Err(io::Error::new(
                original_error.kind(),
                format!("{original_error}; rollback cleanup also failed: {cleanup_error}"),
            )),
        },
        Err(rollback_error) => Err(io::Error::new(
            original_error.kind(),
            format!("{original_error}; rollback also failed: {rollback_error}"),
        )),
    }
}

fn sync_parent(path: &Path) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    File::open(parent)?.sync_all()
}

fn identity_from_metadata(metadata: &fs::Metadata) -> FileIdentity {
    FileIdentity {
        _device: metadata.dev(),
        _inode: metadata.ino(),
    }
}

fn file_identity(path: &Path) -> io::Result<FileIdentity> {
    fs::symlink_metadata(path).map(|metadata| identity_from_metadata(&metadata))
}

fn remove_if_identity(path: &Path, expected: FileIdentity) -> io::Result<bool> {
    match file_identity(path) {
        Ok(actual) if actual == expected => match fs::remove_file(path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error),
        },
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "temporary file identity changed; preserving it for recovery",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error),
    }
}

fn remove_managed(path: &Path) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    let quarantine = unique_temporary_path(parent);
    (|| -> io::Result<()> {
        #[cfg(test)]
        run_before_exchange();
        match rename_noreplace(path, &quarantine) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
        let contents = match read_nofollow(&quarantine) {
            Ok(contents) => contents,
            Err(source) => {
                let error = io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "autostart entry changed to a non-regular file",
                );
                return match rename_noreplace(&quarantine, path) {
                    Ok(()) => Err(error),
                    Err(_) => Err(io::Error::new(
                        error.kind(),
                        format!(
                            "{error}; it remains at {} because restore failed: {source}",
                            quarantine.display()
                        ),
                    )),
                };
            }
        };
        if parse_managed_entry(&contents).is_none() {
            let error = io::Error::new(
                io::ErrorKind::AlreadyExists,
                "autostart entry changed to an unmanaged file; restored it",
            );
            let preserve = sibling_name(path, "unmanaged");
            #[cfg(test)]
            run_before_restore();
            if let Err(restore_error) = rename_noreplace(&quarantine, path) {
                if let Err(exchange_error) = rename_exchange(&quarantine, path) {
                    return Err(io::Error::new(
                        error.kind(),
                        format!(
                            "{error}; could not restore it because {restore_error}; atomic exchange also failed: {exchange_error}; it remains at {}",
                            quarantine.display()
                        ),
                    ));
                }
                fs::rename(&quarantine, &preserve).map_err(|preserve_error| {
                    io::Error::new(
                        error.kind(),
                        format!(
                            "{error}; could not restore it because {restore_error}; could not preserve the concurrent entry because {preserve_error}; it remains at {}",
                            quarantine.display()
                        ),
                    )
                })?;
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "{error}; the concurrent entry was preserved at {}",
                        preserve.display()
                    ),
                ));
            }
            return Err(error);
        }
        fs::remove_file(&quarantine)?;
        sync_parent(path)
    })()
}

fn sibling_name(path: &Path, suffix: &str) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let id = TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(
        ".wcenter.desktop.{}.{id}.{suffix}",
        std::process::id()
    ))
}

fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    renameat2_retry(from, to, libc::RENAME_NOREPLACE)
}

fn rename_exchange(from: &Path, to: &Path) -> io::Result<()> {
    renameat2_retry(from, to, libc::RENAME_EXCHANGE)
}

fn renameat2_retry(from: &Path, to: &Path, flags: libc::c_uint) -> io::Result<()> {
    loop {
        match renameat2(from, to, flags) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

fn renameat2(from: &Path, to: &Path, flags: libc::c_uint) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;

    let from = CString::new(from.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let to = CString::new(to.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    // SAFETY: both C strings are NUL-terminated and valid for this call. The
    // paths are absolute and refer to entries in the same directory.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            flags,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn is_executable(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

fn fixed_entry_path() -> Result<PathBuf, AutostartError> {
    fixed_entry_path_from(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
}

fn fixed_entry_path_from(
    xdg_config_home: Option<OsString>,
    home: Option<OsString>,
) -> Result<PathBuf, AutostartError> {
    let config = xdg_config_home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })
        .ok_or_else(|| {
            AutostartError::Environment(
                "HOME is not set and XDG_CONFIG_HOME is empty or unset".into(),
            )
        })?;
    if !config.is_absolute() {
        return Err(AutostartError::Environment(format!(
            "autostart config directory is not absolute: {}",
            config.display()
        )));
    }
    Ok(config.join("autostart/wcenter.desktop"))
}

fn read_entry(path: &Path) -> Result<Option<Vec<u8>>, AutostartError> {
    let mut file = match open_regular_nofollow(path) {
        Ok(file) => file,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) if source.raw_os_error() == Some(libc::ELOOP) => {
            return Err(AutostartError::NonRegular(path.to_path_buf()));
        }
        Err(source) => {
            return Err(AutostartError::Io {
                operation: "open",
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let metadata = file.metadata().map_err(|source| AutostartError::Io {
        operation: "inspect",
        path: path.to_path_buf(),
        source,
    })?;
    if !metadata.file_type().is_file() {
        return Err(AutostartError::NonRegular(path.to_path_buf()));
    }
    let mut contents = Vec::new();
    file.read_to_end(&mut contents)
        .map_err(|source| AutostartError::Io {
            operation: "read",
            path: path.to_path_buf(),
            source,
        })?;
    Ok(Some(contents))
}

fn open_regular_nofollow(path: &Path) -> io::Result<File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "autostart entry is not a regular file",
        ));
    }
    Ok(file)
}

fn read_nofollow(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = open_regular_nofollow(path)?;
    let mut contents = Vec::new();
    file.read_to_end(&mut contents)?;
    Ok(contents)
}

#[derive(Debug, Eq, PartialEq)]
struct DesktopEntry {
    exec: Vec<String>,
}

fn parse_managed_entry(contents: &[u8]) -> Option<DesktopEntry> {
    let contents = std::str::from_utf8(contents).ok()?;
    let mut groups = HashSet::new();
    let mut current_group: Option<String> = None;
    let mut keys_in_group = HashSet::new();
    let mut desktop_keys = HashSet::new();
    let mut values = std::collections::HashMap::<String, String>::new();
    let mut marker_count = 0;

    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let group = line.get(1..line.len() - 1)?;
            if group.is_empty() || !groups.insert(group.to_string()) {
                return None;
            }
            current_group = Some(group.to_string());
            keys_in_group.clear();
            continue;
        }
        let group = current_group.as_deref()?;
        let (key, raw_value) = line.split_once('=')?;
        let key = key.trim();
        if key.is_empty() || !keys_in_group.insert(key.to_string()) {
            return None;
        }
        let value = decode_desktop_value(raw_value.trim_start())?;
        if key == "X-Wcenter-Managed" {
            marker_count += 1;
        }
        if group == "Desktop Entry" {
            if !desktop_keys.insert(key.to_string()) {
                return None;
            }
            values.insert(key.to_string(), value);
        }
    }

    if !groups.contains("Desktop Entry")
        || values.get("Type").map(String::as_str) != Some("Application")
        || values.get("Name").is_none_or(|name| name.trim().is_empty())
        || values.get("X-Wcenter-Managed").map(String::as_str) != Some("true")
        || marker_count != 1
    {
        return None;
    }
    let exec = parse_exec(values.get("Exec")?)?;
    if exec
        .first()
        .is_none_or(|program| !Path::new(program).is_absolute())
    {
        return None;
    }
    Some(DesktopEntry { exec })
}

fn decode_desktop_value(raw: &str) -> Option<String> {
    let mut decoded = String::with_capacity(raw.len());
    let mut characters = raw.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            decoded.push(character);
            continue;
        }
        match characters.next()? {
            's' => decoded.push(' '),
            'n' => decoded.push('\n'),
            't' => decoded.push('\t'),
            'r' => decoded.push('\r'),
            '\\' => decoded.push('\\'),
            _ => return None,
        }
    }
    Some(decoded)
}

fn parse_exec(value: &str) -> Option<Vec<String>> {
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut in_double_quotes = false;
    let mut quoted = false;
    let mut characters = value.chars().peekable();

    while let Some(character) = characters.next() {
        if in_double_quotes {
            match character {
                '"' => in_double_quotes = false,
                '%' if characters.peek() == Some(&'%') => {
                    characters.next();
                    current.push('%');
                }
                '%' => return None,
                '\\' => match characters.next()? {
                    escaped @ ('"' | '\\' | '`' | '$') => current.push(escaped),
                    _ => return None,
                },
                other => current.push(other),
            }
            continue;
        }
        match character {
            '"' => {
                in_double_quotes = true;
                quoted = true;
            }
            '%' if characters.peek() == Some(&'%') => {
                characters.next();
                current.push('%');
            }
            '%' => return None,
            '\'' => return None,
            '\\' => {
                current.push(characters.next()?);
                quoted = true;
            }
            character if character.is_whitespace() => {
                if !current.is_empty() || quoted {
                    arguments.push(std::mem::take(&mut current));
                    quoted = false;
                }
            }
            other => current.push(other),
        }
    }
    if in_double_quotes {
        return None;
    }
    if !current.is_empty() || quoted {
        arguments.push(current);
    }
    if arguments.is_empty() {
        return None;
    }
    Some(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "wcenter-autostart-test-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temporary directory");
            Self(path)
        }

        fn join(&self, path: &str) -> PathBuf {
            self.0.join(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn status_is_enabled_only_for_a_valid_managed_entry() {
        let temp = TempDir::new();
        let entry = temp.join("autostart/wcenter.desktop");
        fs::create_dir_all(entry.parent().expect("entry has parent"))
            .expect("create autostart dir");
        fs::write(
            &entry,
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=\"/opt/wcenter\"\nX-Wcenter-Managed=true\n",
        )
        .expect("write managed entry");
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        let autostart = XdgAutostart::for_test(entry, executable);

        assert!(autostart.status().expect("read managed state"));
    }

    #[test]
    fn status_rejects_missing_required_keys_and_duplicate_markers() {
        let temp = TempDir::new();
        let entry = temp.join("autostart/wcenter.desktop");
        fs::create_dir_all(entry.parent().expect("entry has parent"))
            .expect("create autostart dir");
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);

        for contents in [
            "[Desktop Entry]\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Application\nName=wcenter\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=/opt/wcenter\n",
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=/opt/wcenter\nX-Wcenter-Managed=true\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Application\nType=Application\nName=wcenter\nExec=/opt/wcenter\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Application\nName=\nExec=/opt/wcenter\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Application\nName=   \nExec=/opt/wcenter\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Application\nName=wcenter\nName=other\nExec=/opt/wcenter\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Desktop\nName=wcenter\nExec=/opt/wcenter\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=relative/wcenter\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec='/opt/wcenter'\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=\"/opt/wcenter\nX-Wcenter-Managed=true\n",
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=/opt/wcenter\nX-Wcenter-Managed=true\ntrailing-garbage\n",
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=/opt/wcenter\nX-Wcenter-Managed=true\n[Desktop Entry]\n",
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=/opt/wcenter\nX-Wcenter-Managed=false\n",
        ] {
            fs::write(&entry, contents).expect("write invalid entry");
            assert!(
                !autostart.status().expect("invalid entries are unmanaged"),
                "entry must not enable autostart:\n{contents}"
            );
        }
    }

    #[test]
    fn status_ignores_unrelated_keys_but_rejects_conflicting_required_keys() {
        let temp = TempDir::new();
        let entry = temp.join("autostart/wcenter.desktop");
        fs::create_dir_all(entry.parent().expect("entry has parent"))
            .expect("create autostart dir");
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);
        fs::write(
            &entry,
            "[Desktop Entry]\nType=Application\nName=wcenter\nComment=Unrelated value\nExec=/opt/wcenter\nUnknownKey=anything\nX-Wcenter-Managed=true\n",
        )
        .expect("write entry with extra keys");
        assert!(autostart.status().expect("extra keys remain valid"));

        fs::write(
            &entry,
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=/opt/wcenter\nExec=/opt/other\nX-Wcenter-Managed=true\n",
        )
        .expect("write conflicting Exec key");
        assert!(!autostart.status().expect("conflicting Exec is invalid"));
    }

    #[test]
    fn marker_must_appear_exactly_once_across_the_whole_desktop_file() {
        let temp = TempDir::new();
        let entry = temp.join("autostart/wcenter.desktop");
        fs::create_dir_all(entry.parent().expect("entry has parent"))
            .expect("create autostart dir");
        fs::write(
            &entry,
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=wcenter\n\
             Exec=/opt/wcenter\n\
             X-Wcenter-Managed=true\n\
             [X-Other]\n\
             X-Wcenter-Managed=true\n",
        )
        .expect("write entry with marker in a second valid group");
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        let autostart = XdgAutostart::for_test(entry, executable);

        assert!(!autostart.status().expect("duplicate marker is unmanaged"));
    }

    #[test]
    fn status_is_disabled_for_missing_empty_or_unmanaged_entries() {
        let temp = TempDir::new();
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);
        assert!(
            !autostart.status().expect("read missing state"),
            "a first run must not report Autostart enabled"
        );

        fs::create_dir_all(entry.parent().expect("entry has parent"))
            .expect("create autostart dir");
        fs::write(&entry, "").expect("write empty file");
        assert!(!autostart.status().expect("read empty state"));
        fs::write(
            &entry,
            "[Desktop Entry]\nType=Application\nExec=/usr/bin/other\n",
        )
        .expect("write unmanaged file");
        assert!(!autostart.status().expect("read unmanaged state"));
    }

    #[test]
    fn enable_refuses_a_non_executable_without_creating_an_entry() {
        let temp = TempDir::new();
        let executable = temp.join("wcenter");
        fs::write(&executable, "not executable").expect("write non-executable placeholder");
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);

        assert!(matches!(
            autostart.enable(),
            Err(AutostartError::ExecutableNotExecutable(_))
        ));
        assert!(
            !entry.exists(),
            "validation failure must not create an entry"
        );
    }

    #[test]
    fn enable_writes_a_managed_entry_for_the_absolute_executable() {
        let temp = TempDir::new();
        let executable = temp.join("Application Folder/wcenter");
        fs::create_dir_all(executable.parent().expect("executable has parent"))
            .expect("create executable directory");
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable.clone());

        autostart.enable().expect("enable autostart");

        let contents = fs::read_to_string(&entry).expect("read written entry");
        assert!(contents.contains("X-Wcenter-Managed=true"));
        assert!(contents.contains(&format!("Exec=\"{}\"", executable.display())));
        assert!(autostart.status().expect("read back enabled state"));
    }

    #[test]
    fn enable_quotes_exec_arguments_and_preserves_absolute_paths() {
        let temp = TempDir::new();
        let executable =
            temp.join("Application Folder/$HOME/`winner`/back\\slash/\"double\"/'single'/wcenter");
        fs::create_dir_all(executable.parent().expect("executable has parent"))
            .expect("create executable directory");
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable.clone());

        autostart.enable().expect("enable autostart");

        let contents = fs::read(&entry).expect("read written entry");
        let parsed = parse_managed_entry(&contents).expect("written entry is valid");
        assert_eq!(parsed.exec, vec![executable.to_string_lossy().into_owned()]);
        if let Some(glib_arguments) = glib_shell_parse(
            &quote_exec(executable.to_str().expect("fixture executable is UTF-8"))
                .replace("%%", "%"),
        ) {
            assert_eq!(glib_arguments, parsed.exec);
        }
        let output = std::process::Command::new("desktop-file-validate")
            .arg(&entry)
            .output();
        if let Ok(output) = output {
            assert!(
                output.status.success(),
                "desktop-file-validate rejected the entry (status {:?}):\n{}\n{}",
                output.status.code(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr),
            );
        }
        assert!(autostart.status().expect("read back enabled state"));
    }

    #[test]
    fn enable_escapes_exec_field_codes_in_the_absolute_path() {
        let temp = TempDir::new();
        let executable = temp.join("Application 100% $HOME `backtick` 'single'/wcenter");
        let marker = temp.join("launched");
        fs::create_dir_all(executable.parent().expect("executable has parent"))
            .expect("create executable directory");
        fs::write(
            &executable,
            format!("#!/bin/sh\n: > '{}'\n", marker.display()),
        )
        .expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable.clone());

        autostart.enable().expect("enable autostart");

        let contents = fs::read(&entry).expect("read entry");
        let parsed = parse_managed_entry(&contents).expect("written entry is valid");
        assert_eq!(parsed.exec[0], "/bin/sh");
        assert_eq!(parsed.exec[1], "-c");
        let output = std::process::Command::new("desktop-file-validate")
            .arg(&entry)
            .output()
            .expect("run desktop-file-validate");
        assert!(
            output.status.success(),
            "desktop-file-validate rejected the entry (status {:?}):\n{}\n{}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        let launch = std::process::Command::new("gio")
            .arg("launch")
            .arg(&entry)
            .status()
            .expect("run gio launch");
        assert!(launch.success(), "gio launch rejected the entry");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !marker.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(marker.exists(), "gio launch did not invoke the executable");
        assert!(autostart.status().expect("read back enabled state"));
    }

    #[test]
    fn enable_refuses_a_non_utf8_executable_path() {
        use std::os::unix::ffi::OsStringExt;

        let temp = TempDir::new();
        let executable = temp.0.join(OsString::from_vec(b"wcenter-\xff".to_vec()));
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);

        assert!(matches!(
            autostart.enable(),
            Err(AutostartError::ExecutableNotUtf8)
        ));
        assert!(!entry.exists(), "unrepresentable paths must not be written");
    }

    #[test]
    fn enable_refuses_a_path_with_control_characters() {
        use std::os::unix::ffi::OsStringExt;

        let temp = TempDir::new();
        let executable = temp.0.join(OsString::from_vec(b"wcenter\nname".to_vec()));
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);

        assert!(autostart.enable().is_err());
        assert!(!entry.exists());
    }

    #[test]
    fn enable_refuses_a_path_containing_nul() {
        let temp = TempDir::new();
        let executable = temp.join("wcenter\u{0}name");
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable.clone());

        assert!(matches!(
            autostart.enable(),
            Err(AutostartError::ExecutableUnrepresentable)
        ));
        assert!(!entry.exists());
    }

    #[test]
    fn unmanaged_entry_is_neither_overwritten_nor_deleted() {
        let temp = TempDir::new();
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        fs::create_dir_all(entry.parent().expect("entry has parent"))
            .expect("create autostart dir");
        let unrelated = "[Desktop Entry]\nType=Application\nExec=/usr/bin/unrelated\n";
        fs::write(&entry, unrelated).expect("write unrelated entry");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);

        assert!(matches!(
            autostart.enable(),
            Err(AutostartError::Unmanaged(path)) if path == entry
        ));
        assert_eq!(
            fs::read_to_string(&entry).expect("unrelated entry remains readable"),
            unrelated
        );
        assert!(matches!(
            autostart.disable(),
            Err(AutostartError::Unmanaged(path)) if path == entry
        ));
        assert_eq!(
            fs::read_to_string(&entry).expect("unrelated entry remains after disable"),
            unrelated
        );
    }

    #[test]
    fn exchange_restores_an_unmanaged_file_that_raced_the_replace() {
        let temp = TempDir::new();
        let parent = temp.join("autostart");
        fs::create_dir_all(&parent).expect("create autostart dir");
        let destination = parent.join("wcenter.desktop");
        fs::write(
            &destination,
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=/opt/wcenter\nX-Wcenter-Managed=true\n",
        )
        .expect("write initial managed entry");
        let temporary = unique_temporary_path(&parent);
        fs::write(
            &temporary,
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=/opt/replacement\nX-Wcenter-Managed=true\n",
        )
        .expect("write replacement");

        let raced_contents =
            "[Desktop Entry]\nType=Application\nName=unrelated\nExec=/usr/bin/unrelated\n";
        let raced_destination = destination.clone();
        set_before_exchange(move || {
            fs::write(&raced_destination, raced_contents).expect("swap in unrelated entry");
        });

        let result = replace_with_verified_exchange(&temporary, &destination);
        assert!(matches!(
            result,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(
            fs::read_to_string(&destination).expect("raced file remains"),
            raced_contents
        );
        assert!(!temporary.exists(), "our temporary file is cleaned up");
    }

    #[test]
    fn disable_removes_only_a_managed_entry_and_is_idempotent() {
        let temp = TempDir::new();
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);
        autostart.enable().expect("enable autostart");
        assert!(autostart.status().expect("read enabled state"));

        autostart.disable().expect("disable autostart");
        assert!(!entry.exists(), "managed entry is removed");
        assert!(!autostart.status().expect("read disabled state"));
        autostart.disable().expect("disabling again is idempotent");
    }

    #[test]
    fn disable_preserves_a_file_swapped_in_before_the_quarantine_rename() {
        let temp = TempDir::new();
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);
        autostart.enable().expect("enable autostart");
        let raced_contents =
            "[Desktop Entry]\nType=Application\nName=unrelated\nExec=/usr/bin/unrelated\n";
        let raced_entry = entry.clone();
        set_before_exchange(move || {
            fs::write(&raced_entry, raced_contents).expect("swap in unrelated entry");
        });

        assert!(matches!(
            autostart.disable(),
            Err(AutostartError::Unmanaged(path)) if path == entry
        ));
        assert_eq!(
            fs::read_to_string(&entry).expect("raced entry remains"),
            raced_contents
        );
    }

    #[test]
    fn disable_restores_original_and_preserves_a_file_that_wins_the_restore_race() {
        let temp = TempDir::new();
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);
        autostart.enable().expect("enable autostart");
        let raced_contents =
            "[Desktop Entry]\nType=Application\nName=unrelated\nExec=/usr/bin/unrelated\n";
        let raced_entry = entry.clone();
        set_before_exchange(move || {
            fs::write(&raced_entry, raced_contents).expect("swap in unrelated entry");
        });
        let raced_entry = entry.clone();
        set_before_restore(move || {
            fs::write(raced_entry, "concurrent restore winner").expect("win the restore race");
        });

        assert!(matches!(
            autostart.disable(),
            Err(AutostartError::Unmanaged(path)) if path == entry
        ));
        assert_eq!(
            fs::read_to_string(&entry).expect("the quarantined entry is restored"),
            raced_contents
        );
        let autostart_dir = entry.parent().expect("entry has parent");
        let preserved = fs::read_dir(autostart_dir)
            .expect("read autostart directory")
            .filter_map(Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().ends_with(".unmanaged"))
            .expect("concurrent entry preserved");
        assert_eq!(
            fs::read_to_string(preserved.path()).expect("read preserved entry"),
            "concurrent restore winner"
        );
    }

    #[test]
    fn non_regular_entries_are_never_followed_or_removed() {
        let temp = TempDir::new();
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        fs::create_dir_all(entry.parent().expect("entry has parent"))
            .expect("create autostart dir");
        let target = temp.join("unrelated");
        let unrelated = "[Desktop Entry]\nType=Application\nExec=/usr/bin/unrelated\n";
        fs::write(&target, unrelated).expect("write symlink target");
        std::os::unix::fs::symlink(&target, &entry).expect("create symlink entry");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);

        assert!(!autostart.status().expect("status ignores non-regular path"));
        assert!(matches!(
            autostart.enable(),
            Err(AutostartError::NonRegular(path)) if path == entry
        ));
        assert!(matches!(
            autostart.disable(),
            Err(AutostartError::NonRegular(path)) if path == entry
        ));
        assert_eq!(
            fs::read_to_string(&target).expect("symlink target remains"),
            unrelated
        );
        assert_eq!(
            fs::read_link(&entry).expect("symlink entry remains"),
            target
        );
    }

    #[test]
    fn exchange_swap_failure_cleans_up_without_touching_existing_entry() {
        let temp = TempDir::new();
        let parent = temp.join("autostart");
        fs::create_dir_all(&parent).expect("create autostart dir");
        let destination = parent.join("wcenter.desktop");
        let previous = "[Desktop Entry]\nType=Application\nName=wcenter\nExec=/opt/previous\nX-Wcenter-Managed=true\n";
        fs::write(&destination, previous).expect("write initial managed entry");
        let temporary = unique_temporary_path(&parent);
        fs::write(&temporary, "replacement").expect("write replacement");
        let previous_destination = destination.clone();
        set_before_exchange(move || {
            fs::rename(
                &previous_destination,
                previous_destination.with_extension("away"),
            )
            .expect("move destination away");
        });

        assert!(replace_with_verified_exchange(&temporary, &destination).is_err());
        assert_eq!(
            fs::read_to_string(destination.with_extension("away")).expect("previous entry remains"),
            previous
        );
        assert!(!destination.exists());
        assert!(!temporary.exists(), "temporary replacement is cleaned up");
    }

    #[test]
    fn enable_restores_a_managed_entry_to_the_current_executable() {
        let temp = TempDir::new();
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable.clone());
        fs::create_dir_all(entry.parent().expect("entry has parent"))
            .expect("create autostart dir");
        fs::write(
            &entry,
            "[Desktop Entry]\nType=Application\nName=wcenter\nExec=\"/old/wcenter\"\nX-Wcenter-Managed=true\n",
        )
        .expect("write stale managed entry");

        autostart.enable().expect("replace managed entry");

        let contents = fs::read_to_string(&entry).expect("read refreshed entry");
        assert!(contents.contains(&format!("Exec=\"{}\"", executable.display())));
        assert!(autostart.status().expect("read refreshed state"));
    }

    #[test]
    fn failed_enable_preserves_a_previous_managed_entry_when_the_temporary_path_is_occupied() {
        let temp = TempDir::new();
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);
        fs::create_dir_all(entry.parent().expect("entry has parent"))
            .expect("create autostart dir");
        let previous = "[Desktop Entry]\nType=Application\nName=wcenter\nExec=\"/old/wcenter\"\nX-Wcenter-Managed=true\n";
        fs::write(&entry, previous).expect("write previous managed entry");

        let parent = entry.parent().expect("entry has parent");
        let temporary = unique_temporary_path(parent);
        fs::write(&temporary, "occupied").expect("occupy the temporary path for this process");
        let parent_metadata = fs::metadata(parent).expect("inspect autostart directory");
        let parent_mode = permissions_mode(&parent_metadata);
        set_directory_read_only(parent);
        let result = autostart.enable();
        restore_permissions(parent, parent_mode);
        let _ = fs::remove_file(&temporary);

        assert!(result.is_err(), "failed write must not report success");
        assert_eq!(
            fs::read_to_string(&entry).expect("previous managed entry is preserved"),
            previous
        );
        assert!(autostart.status().expect("actual state remains enabled"));
    }

    #[test]
    fn failed_disable_preserves_the_managed_entry() {
        let temp = TempDir::new();
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable);
        autostart.enable().expect("enable autostart");
        let parent = entry.parent().expect("entry has parent");
        let entry_metadata = fs::metadata(&entry).expect("inspect entry");
        let entry_mode = permissions_mode(&entry_metadata);
        set_directory_read_only(parent);
        let result = autostart.disable();
        restore_permissions(parent, 0o755);
        set_file_permissions(&entry, entry_mode);

        match result {
            Err(_) => {
                assert!(autostart.status().expect("actual state remains enabled"));
                assert!(entry.exists(), "managed entry remains after failed removal");
            }
            Ok(()) => {
                assert!(
                    !autostart
                        .status()
                        .expect("actual state is disabled after removal")
                );
                assert!(
                    !entry.exists(),
                    "reported removal must actually remove the entry"
                );
            }
        }
    }

    #[test]
    fn fixed_path_prefers_nonempty_xdg_config_home_and_falls_back_to_home() {
        let old_config = std::env::var_os("XDG_CONFIG_HOME");
        let old_home = std::env::var_os("HOME");
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", "/tmp/wcenter-xdg-config");
            std::env::set_var("HOME", "/tmp/wcenter-home");
        }
        assert_eq!(
            fixed_entry_path().expect("fixed path from environment"),
            PathBuf::from("/tmp/wcenter-xdg-config/autostart/wcenter.desktop")
        );
        unsafe { std::env::set_var("XDG_CONFIG_HOME", "") };
        assert_eq!(
            fixed_entry_path().expect("fixed path from HOME fallback"),
            PathBuf::from("/tmp/wcenter-home/.config/autostart/wcenter.desktop")
        );
        restore_env("XDG_CONFIG_HOME", old_config);
        restore_env("HOME", old_home);
    }

    #[test]
    fn fixed_path_rejects_missing_absolute_environment_roots() {
        assert!(matches!(
            fixed_entry_path_from(None, None),
            Err(AutostartError::Environment(_))
        ));
        assert!(matches!(
            fixed_entry_path_from(Some(OsString::new()), None),
            Err(AutostartError::Environment(_))
        ));
        assert!(matches!(
            fixed_entry_path_from(Some("relative-config".into()), None),
            Err(AutostartError::Environment(_))
        ));
    }

    fn make_executable(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("make executable");
        }
        #[cfg(not(unix))]
        let _ = path;
    }

    fn permissions_mode(metadata: &fs::Metadata) -> u32 {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode()
        }
        #[cfg(not(unix))]
        {
            let _ = metadata;
            0
        }
    }

    fn set_directory_read_only(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o555))
                .expect("make directory read-only");
        }
        #[cfg(not(unix))]
        let _ = path;
    }

    fn set_file_permissions(path: &Path, mode: u32) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(mode))
                .expect("restore file permissions");
        }
        #[cfg(not(unix))]
        {
            let _ = (path, mode);
        }
    }

    fn restore_permissions(path: &Path, mode: u32) {
        set_file_permissions(path, mode);
    }

    fn restore_env(key: &str, value: Option<std::ffi::OsString>) {
        unsafe {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }

    #[repr(C)]
    struct GError {
        domain: u32,
        code: i32,
        message: *mut libc::c_char,
    }

    type ShellParseArgv = unsafe extern "C" fn(
        *const libc::c_char,
        *mut libc::c_int,
        *mut *mut *mut libc::c_char,
        *mut *mut GError,
    ) -> libc::c_int;
    type Strfreev = unsafe extern "C" fn(*mut *mut libc::c_char);
    type ErrorFree = unsafe extern "C" fn(*mut GError);

    fn glib_shell_parse(command_line: &str) -> Option<Vec<String>> {
        use std::ffi::{CStr, CString};

        let command_line = CString::new(command_line).ok()?;
        let library = CString::new("libglib-2.0.so.0").ok()?;
        let parse_symbol = CString::new("g_shell_parse_argv").ok()?;
        let free_symbol = CString::new("g_strfreev").ok()?;
        let error_free_symbol = CString::new("g_error_free").ok()?;
        // SAFETY: the library and symbol names are stable C strings. The
        // resolved functions use GLib's documented signatures.
        let handle = unsafe { libc::dlopen(library.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            return None;
        }
        let parse = unsafe {
            let pointer = libc::dlsym(handle, parse_symbol.as_ptr());
            if pointer.is_null() {
                libc::dlclose(handle);
                return None;
            }
            std::mem::transmute::<*mut libc::c_void, ShellParseArgv>(pointer)
        };
        let free = unsafe {
            let pointer = libc::dlsym(handle, free_symbol.as_ptr());
            if pointer.is_null() {
                libc::dlclose(handle);
                return None;
            }
            std::mem::transmute::<*mut libc::c_void, Strfreev>(pointer)
        };
        let free_error = unsafe {
            let pointer = libc::dlsym(handle, error_free_symbol.as_ptr());
            if pointer.is_null() {
                libc::dlclose(handle);
                return None;
            }
            std::mem::transmute::<*mut libc::c_void, ErrorFree>(pointer)
        };

        let mut argc = 0;
        let mut argv = std::ptr::null_mut();
        let mut error = std::ptr::null_mut();
        // SAFETY: all pointers are valid for the call, and GLib owns the
        // returned vector and error until they are freed below.
        let success = unsafe { parse(command_line.as_ptr(), &mut argc, &mut argv, &mut error) };
        if success == 0 {
            if !error.is_null() {
                unsafe { free_error(error) };
            }
            unsafe { libc::dlclose(handle) };
            return None;
        }
        // SAFETY: GLib returned `argc` valid NUL-terminated strings.
        let result = unsafe {
            std::slice::from_raw_parts(argv, argc as usize)
                .iter()
                .map(|argument| CStr::from_ptr(*argument).to_str().map(str::to_owned))
                .collect::<Result<Vec<_>, _>>()
                .ok()
        };
        unsafe {
            free(argv);
            libc::dlclose(handle);
        }
        result
    }
}
