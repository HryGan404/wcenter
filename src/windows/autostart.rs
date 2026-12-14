//! Managed current-user Autostart through a Windows Run value.

use std::io;
use std::path::{Path, PathBuf};

use crate::effects::autostart::{Autostart, AutostartError, WINDOWS_MANAGED_MARKER};

pub trait RegistryEffect {
    fn read(&self, value_name: &str) -> io::Result<Option<String>>;
    fn write(&self, value_name: &str, command: &str) -> io::Result<()>;
    fn delete(&self, value_name: &str) -> io::Result<()>;
}

pub const VALUE_NAME: &str = "wcenter";
#[cfg(target_os = "windows")]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub struct WindowsAutostart<R> {
    registry: R,
    current_executable: PathBuf,
}

#[cfg(target_os = "windows")]
pub struct CurrentUserRun;

impl<R> WindowsAutostart<R> {
    pub fn new(registry: R, current_executable: PathBuf) -> Self {
        Self {
            registry,
            current_executable,
        }
    }
}

#[cfg(target_os = "windows")]
impl WindowsAutostart<CurrentUserRun> {
    pub fn from_environment() -> Self {
        Self::new(CurrentUserRun, std::env::current_exe().unwrap_or_default())
    }
}

#[cfg(target_os = "windows")]
impl RegistryEffect for CurrentUserRun {
    fn read(&self, value_name: &str) -> io::Result<Option<String>> {
        use std::ptr;

        use windows_sys::Win32::Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS,
        };
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, REG_SZ, RegOpenKeyExW, RegQueryValueExW,
        };

        let subkey = wide(RUN_KEY);
        let name = wide(value_name);
        let mut key: HKEY = ptr::null_mut();
        // SAFETY: the sub-key and owned value names are NUL-terminated UTF-16.
        let result = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut key,
            )
        };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if result != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let key = RegistryKey(key);
        let mut kind = REG_SZ;
        let mut bytes = Vec::<u8>::new();
        loop {
            let mut length = u32::try_from(bytes.len())
                .map_err(|_| io::Error::other("registry value is too large"))?;
            let data = if bytes.is_empty() {
                ptr::null_mut()
            } else {
                bytes.as_mut_ptr()
            };
            // SAFETY: `key` is open; `data` is null for sizing or points to
            // `length` writable bytes.
            let result = unsafe {
                RegQueryValueExW(
                    key.0,
                    name.as_ptr(),
                    ptr::null(),
                    &mut kind,
                    data,
                    &mut length,
                )
            };
            match result {
                ERROR_SUCCESS => {
                    if kind != REG_SZ {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "wcenter autostart value is not REG_SZ",
                        ));
                    }
                    bytes.truncate(length as usize);
                    return Ok(Some(decode_utf16(&bytes)?));
                }
                ERROR_MORE_DATA => bytes.resize(length as usize, 0),
                ERROR_FILE_NOT_FOUND => return Ok(None),
                error => {
                    return Err(io::Error::from_raw_os_error(error as i32));
                }
            }
        }
    }

    fn write(&self, value_name: &str, value: &str) -> io::Result<()> {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCreateKeyExW, RegSetValueExW,
        };

        let subkey = wide(RUN_KEY);
        let name = wide(value_name);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: inputs are NUL-terminated and the output pointer is valid.
        let result = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            )
        };
        if result != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let key = RegistryKey(key);
        let data = encode_utf16(value);
        // SAFETY: the key is open and the data slice covers `cbdata` bytes.
        let result = unsafe {
            RegSetValueExW(
                key.0,
                name.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr().cast(),
                u32::try_from(data.len() * 2)
                    .map_err(|_| io::Error::other("autostart value is too large"))?,
            )
        };
        if result == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(result as i32))
        }
    }

    fn delete(&self, value_name: &str) -> io::Result<()> {
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, RegDeleteValueW, RegOpenKeyExW,
        };

        let subkey = wide(RUN_KEY);
        let name = wide(value_name);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: inputs are NUL-terminated and the output pointer is valid.
        let result = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut key,
            )
        };
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if result != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let key = RegistryKey(key);
        // SAFETY: the key is open and the value name is NUL-terminated.
        let result = unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
        if result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(result as i32))
        }
    }
}

impl<R: RegistryEffect> Autostart for WindowsAutostart<R> {
    fn status(&self) -> Result<bool, AutostartError> {
        let Some(command) = self.read_value()? else {
            return Ok(false);
        };
        let Some(path) = parse_managed_command(&command) else {
            return Err(AutostartError::UnmanagedValue(VALUE_NAME.into()));
        };
        Ok(path.exists())
    }

    fn enable(&self) -> Result<(), AutostartError> {
        if !self.current_executable.is_absolute() {
            return Err(AutostartError::ExecutableNotAbsolute(
                self.current_executable.clone(),
            ));
        }
        if let Some(command) = self.read_value()? {
            if parse_managed_command(&command).is_none() {
                return Err(AutostartError::UnmanagedValue(VALUE_NAME.into()));
            }
        }
        self.registry
            .write(VALUE_NAME, &managed_command(&self.current_executable))
            .map_err(|source| AutostartError::Registry {
                operation: "write",
                source,
            })
    }

    fn disable(&self) -> Result<(), AutostartError> {
        if let Some(command) = self.read_value()? {
            if parse_managed_command(&command).is_none() {
                return Err(AutostartError::UnmanagedValue(VALUE_NAME.into()));
            }
        }
        self.registry
            .delete(VALUE_NAME)
            .map_err(|source| AutostartError::Registry {
                operation: "delete",
                source,
            })
    }
}

impl<R: RegistryEffect> WindowsAutostart<R> {
    fn read_value(&self) -> Result<Option<String>, AutostartError> {
        self.registry
            .read(VALUE_NAME)
            .map_err(|source| AutostartError::Registry {
                operation: "read",
                source,
            })
    }
}

fn managed_command(current_executable: &Path) -> String {
    let executable = current_executable.to_string_lossy().replace('"', "\"\"");
    format!("\"{executable}\" {WINDOWS_MANAGED_MARKER}")
}

fn parse_managed_command(command: &str) -> Option<PathBuf> {
    let rest = command.strip_prefix('"')?;
    let suffix = format!("\" {WINDOWS_MANAGED_MARKER}");
    let executable = rest.strip_suffix(&suffix)?.replace("\"\"", "\"");
    let path = PathBuf::from(executable);
    path.is_absolute().then_some(path)
}

#[cfg(target_os = "windows")]
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

#[cfg(target_os = "windows")]
fn encode_utf16(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

#[cfg(any(target_os = "windows", test))]
fn decode_utf16(bytes: &[u8]) -> io::Result<String> {
    if bytes.len() % 2 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "registry REG_SZ value has odd byte length",
        ));
    }
    let units = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect::<Vec<_>>();
    let value = String::from_utf16(&units).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "registry REG_SZ value is not valid UTF-16",
        )
    })?;
    Ok(value.strip_suffix('\0').unwrap_or(&value).to_owned())
}

#[cfg(target_os = "windows")]
struct RegistryKey(windows_sys::Win32::System::Registry::HKEY);

#[cfg(target_os = "windows")]
impl Drop for RegistryKey {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the key handle returned by RegOpenKeyExW.
        unsafe {
            windows_sys::Win32::System::Registry::RegCloseKey(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    #[derive(Default)]
    struct MemoryRegistry {
        value: Mutex<Option<String>>,
    }

    struct TemporaryDirectory(PathBuf);

    impl TemporaryDirectory {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "wcenter-windows-autostart-{label}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("system clock after Unix epoch")
                    .as_nanos()
            ));
            fs::create_dir_all(&path).expect("create temporary directory");
            Self(path)
        }

        fn executable(&self) -> PathBuf {
            let path = self.0.join("wcenter.exe");
            fs::write(&path, "").expect("create executable");
            path
        }
    }

    impl Drop for TemporaryDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl RegistryEffect for MemoryRegistry {
        fn read(&self, value_name: &str) -> io::Result<Option<String>> {
            assert_eq!(value_name, VALUE_NAME);
            Ok(self.value.lock().expect("registry mutex").clone())
        }

        fn write(&self, value_name: &str, value: &str) -> io::Result<()> {
            assert_eq!(value_name, VALUE_NAME);
            *self.value.lock().expect("registry mutex") = Some(value.into());
            Ok(())
        }

        fn delete(&self, value_name: &str) -> io::Result<()> {
            assert_eq!(value_name, VALUE_NAME);
            *self.value.lock().expect("registry mutex") = None;
            Ok(())
        }
    }

    #[test]
    fn first_run_is_off_and_enabling_writes_the_current_executable_once() {
        let temp = TemporaryDirectory::new("enable");
        let executable = temp.executable();
        let autostart = WindowsAutostart::new(MemoryRegistry::default(), executable.clone());

        let registry = &autostart.registry;
        assert!(!autostart.status().expect("autostart is initially off"));
        autostart.enable().expect("enable autostart");
        let command = registry
            .read(VALUE_NAME)
            .expect("read registry")
            .expect("managed value");
        assert_eq!(
            command,
            format!("\"{}\" {WINDOWS_MANAGED_MARKER}", executable.display())
        );
        assert!(autostart.status().expect("autostart is enabled"));
        assert_eq!(
            registry.read(VALUE_NAME).expect("read registry"),
            Some(command)
        );
    }

    #[test]
    fn status_is_off_for_a_managed_path_that_no_longer_exists_and_enable_repairs_it() {
        let temp = TemporaryDirectory::new("repair");
        let executable = temp.executable();
        let registry = MemoryRegistry {
            value: Mutex::new(Some(path_command(&temp.0.join("missing.exe")))),
        };
        let autostart = WindowsAutostart::new(registry, executable.clone());

        assert!(!autostart.status().expect("stale path is off"));
        assert!(
            autostart
                .registry
                .value
                .lock()
                .expect("registry mutex")
                .is_some()
        );
        autostart.enable().expect("repair managed path");
        assert_eq!(
            autostart
                .registry
                .value
                .lock()
                .expect("registry mutex")
                .as_deref(),
            Some(path_command(&executable).as_str())
        );
    }

    #[test]
    fn unmanaged_same_name_value_is_never_overwritten_or_deleted() {
        let temp = TemporaryDirectory::new("unmanaged");
        let executable = temp.executable();
        let original = "\"C:\\unrelated.exe\" --flag";
        let registry = MemoryRegistry {
            value: Mutex::new(Some(original.into())),
        };
        let autostart = WindowsAutostart::new(registry, executable);

        assert!(matches!(
            autostart.status(),
            Err(AutostartError::UnmanagedValue(value)) if value == VALUE_NAME
        ));
        assert!(matches!(
            autostart.enable(),
            Err(AutostartError::UnmanagedValue(value)) if value == VALUE_NAME
        ));
        assert_eq!(
            autostart
                .registry
                .value
                .lock()
                .expect("registry mutex")
                .as_deref(),
            Some(original)
        );
        assert!(matches!(
            autostart.disable(),
            Err(AutostartError::UnmanagedValue(value)) if value == VALUE_NAME
        ));
        assert_eq!(
            autostart
                .registry
                .value
                .lock()
                .expect("registry mutex")
                .as_deref(),
            Some(original)
        );
    }

    #[test]
    fn enable_rejects_a_non_absolute_current_executable() {
        let autostart = WindowsAutostart::new(
            MemoryRegistry::default(),
            PathBuf::from("relative/wcenter.exe"),
        );

        assert!(matches!(
            autostart.enable(),
            Err(AutostartError::ExecutableNotAbsolute(path))
                if path == Path::new("relative/wcenter.exe")
        ));
        assert_eq!(
            autostart.registry.read(VALUE_NAME).expect("read registry"),
            None
        );
    }

    #[test]
    fn registry_utf16_ignores_the_terminating_nul() {
        let command = managed_command(Path::new(r"C:\Program Files\wcenter.exe"));
        let bytes = command
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();

        assert_eq!(decode_utf16(&bytes).expect("decode REG_SZ"), command);
        assert!(
            decode_utf16(&bytes[..bytes.len() - 1]).is_err(),
            "odd byte lengths are invalid"
        );
    }

    #[test]
    fn disable_removes_only_a_managed_value_and_is_idempotent() {
        let temp = TemporaryDirectory::new("disable");
        let executable = temp.executable();
        let autostart = WindowsAutostart::new(MemoryRegistry::default(), executable);
        autostart.enable().expect("enable autostart");

        autostart.disable().expect("disable autostart");
        assert_eq!(
            autostart.registry.read(VALUE_NAME).expect("read registry"),
            None
        );
        autostart.disable().expect("disable is idempotent");
    }

    #[test]
    fn managed_command_round_trips_spaces_and_quotes() {
        let current = std::env::temp_dir().join("a\"b\\wcenter.exe");
        let command = managed_command(&current);
        assert_eq!(parse_managed_command(&command), Some(current));
        assert_eq!(
            parse_managed_command("\"relative.exe\" --wcenter-managed-autostart"),
            None
        );
        assert_eq!(parse_managed_command("\"C:\\wcenter.exe\" --other"), None);
    }

    fn path_command(path: &Path) -> String {
        managed_command(path)
    }
}
