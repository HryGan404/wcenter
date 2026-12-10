//! Desktop-session autostart effect port.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

pub const MANAGED_MARKER: &str = "X-Wcenter-Managed=true";
static TEMP_FILE_ID: AtomicU64 = AtomicU64::new(0);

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
    entry_path: PathBuf,
    executable: Result<PathBuf, String>,
    mutation_lock: Mutex<()>,
}

impl XdgAutostart {
    pub fn from_environment() -> Self {
        Self {
            entry_path: fixed_entry_path(),
            executable: std::env::current_exe().map_err(|error| error.to_string()),
            mutation_lock: Mutex::new(()),
        }
    }

    pub fn from_parts(entry_path: PathBuf, executable: PathBuf) -> Self {
        Self {
            entry_path,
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
        Ok(read_entry(&self.entry_path)?.is_some_and(|contents| is_managed_entry(&contents)))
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
        match read_entry(&self.entry_path)? {
            Some(contents) if !is_managed_entry(&contents) => {
                return Err(AutostartError::Unmanaged(self.entry_path.clone()));
            }
            _ => {}
        }
        let parent = self
            .entry_path
            .parent()
            .ok_or_else(|| AutostartError::Environment("autostart path has no parent".into()))?;
        fs::create_dir_all(parent).map_err(|source| AutostartError::Io {
            operation: "create directory",
            path: parent.to_path_buf(),
            source,
        })?;
        let temporary = unique_temporary_path(parent);
        let write_result =
            write_and_replace(&temporary, &self.entry_path, &desktop_entry(executable));
        if write_result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        write_result.map_err(|source| AutostartError::Io {
            operation: "write",
            path: self.entry_path.clone(),
            source,
        })
    }

    fn disable(&self) -> Result<(), AutostartError> {
        let _guard = self
            .mutation_lock
            .lock()
            .expect("autostart mutation mutex poisoned");
        match read_entry(&self.entry_path)? {
            None => Ok(()),
            Some(contents) if !is_managed_entry(&contents) => {
                Err(AutostartError::Unmanaged(self.entry_path.clone()))
            }
            Some(_) => fs::remove_file(&self.entry_path).map_err(|source| AutostartError::Io {
                operation: "remove",
                path: self.entry_path.clone(),
                source,
            }),
        }
    }
}

fn desktop_entry(executable: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=wcenter\n\
         Exec={}\n\
         Terminal=false\n\
         {MANAGED_MARKER}\n",
        quote_exec(executable)
    )
}

fn quote_exec(executable: &Path) -> String {
    let value = executable.to_string_lossy();
    let mut result = String::with_capacity(value.len() + 2);
    result.push('"');
    let mut characters = value.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\\' => {
                if characters.peek() == Some(&'`') {
                    result.push_str("\\\\");
                } else {
                    result.push_str("\\\\\\\\");
                }
            }
            '"' => result.push_str("\\\\\""),
            '`' => result.push_str("\\\\`"),
            '$' => result.push_str("\\\\$"),
            other => result.push(other),
        }
    }
    result.push('"');
    result
}

fn unique_temporary_path(parent: &Path) -> PathBuf {
    let id = TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".wcenter.desktop.{}.{id}.tmp", std::process::id()))
}

fn write_and_replace(temporary: &Path, destination: &Path, contents: &str) -> io::Result<()> {
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(temporary)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        fs::rename(temporary, destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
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

fn fixed_entry_path() -> PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"));
    config.join("autostart/wcenter.desktop")
}

fn read_entry(path: &Path) -> Result<Option<String>, AutostartError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_file() => {
            Err(AutostartError::NonRegular(path.to_path_buf()))
        }
        Ok(_) => fs::read_to_string(path)
            .map(Some)
            .map_err(|source| AutostartError::Io {
                operation: "read",
                path: path.to_path_buf(),
                source,
            }),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(AutostartError::Io {
            operation: "inspect",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn is_managed_entry(contents: &str) -> bool {
    let mut in_desktop_entry = false;
    let mut valid_group = false;
    let mut managed = false;

    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line == "[Desktop Entry]";
            valid_group |= in_desktop_entry;
            continue;
        }
        if in_desktop_entry && !line.contains('=') {
            return false;
        }
        if in_desktop_entry && line == MANAGED_MARKER {
            managed = true;
        }
    }

    valid_group && managed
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
            "[Desktop Entry]\nType=Application\nExec=\"/opt/wcenter\"\nX-Wcenter-Managed=true\n",
        )
        .expect("write managed entry");
        let executable = temp.join("wcenter");
        fs::write(&executable, "").expect("write executable placeholder");
        let autostart = XdgAutostart::for_test(entry, executable);

        assert!(autostart.status().expect("read managed state"));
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
        let executable = temp.join("Application Folder/$HOME/`winner`/back\\slash/wcenter");
        fs::create_dir_all(executable.parent().expect("executable has parent"))
            .expect("create executable directory");
        fs::write(&executable, "").expect("write executable placeholder");
        make_executable(&executable);
        let entry = temp.join("autostart/wcenter.desktop");
        let autostart = XdgAutostart::for_test(entry.clone(), executable.clone());

        autostart.enable().expect("enable autostart");

        let contents = fs::read_to_string(&entry).expect("read written entry");
        assert!(contents.contains(&format!(
            "Exec=\"{}\"",
            executable
                .to_string_lossy()
                .replace('\\', "\\\\\\\\")
                .replace('`', "\\\\`")
                .replace('$', "\\\\$")
        )));
        assert!(autostart.status().expect("read back enabled state"));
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
            "[Desktop Entry]\nType=Application\nExec=\"/old/wcenter\"\nX-Wcenter-Managed=true\n",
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
        let previous =
            "[Desktop Entry]\nType=Application\nExec=\"/old/wcenter\"\nX-Wcenter-Managed=true\n";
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
            fixed_entry_path(),
            PathBuf::from("/tmp/wcenter-xdg-config/autostart/wcenter.desktop")
        );
        unsafe { std::env::set_var("XDG_CONFIG_HOME", "") };
        assert_eq!(
            fixed_entry_path(),
            PathBuf::from("/tmp/wcenter-home/.config/autostart/wcenter.desktop")
        );
        restore_env("XDG_CONFIG_HOME", old_config);
        restore_env("HOME", old_home);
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
}
