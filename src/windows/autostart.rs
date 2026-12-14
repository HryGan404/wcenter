//! Managed current-user Autostart through a Windows Run value.

use std::io;
use std::path::{Path, PathBuf};

use crate::effects::autostart::{Autostart, AutostartError, WINDOWS_MANAGED_MARKER};

pub trait RegistryEffect: Send + Sync {
    fn read(&self, value_name: &str) -> io::Result<Option<String>>;

    /// Compare `value_name` with `expected` while holding the adapter's
    /// cross-process lock and, when equal, write `replacement`.
    fn compare_and_write(
        &self,
        value_name: &str,
        expected: Option<&str>,
        replacement: &str,
    ) -> io::Result<Result<(), ()>>;

    /// Compare `value_name` with `expected` under the adapter's cross-process
    /// lock and, when equal, delete it.
    fn compare_and_delete(
        &self,
        value_name: &str,
        expected: Option<&str>,
    ) -> io::Result<Result<(), ()>>;
}

#[cfg(target_os = "windows")]
struct WindowsHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(target_os = "windows")]
impl Drop for WindowsHandle {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the mutex handle.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(target_os = "windows")]
struct RegistryLock(WindowsHandle);

#[cfg(target_os = "windows")]
impl RegistryLock {
    fn acquire() -> io::Result<Self> {
        use std::ptr;

        use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};

        let name = wide(LOCK_NAME);
        // SAFETY: the name is NUL-terminated UTF-16 and all output pointers are valid.
        let handle = unsafe {
            windows_sys::Win32::System::Threading::CreateMutexW(ptr::null(), 0, name.as_ptr())
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let key = WindowsHandle(handle);
        // SAFETY: this thread owns a valid mutex handle.
        let result = unsafe { WaitForSingleObject(key.0, INFINITE) };
        if result != WAIT_OBJECT_0 && result != WAIT_ABANDONED {
            return Err(if result == WAIT_FAILED {
                io::Error::last_os_error()
            } else {
                io::Error::other(format!(
                    "unexpected autostart registry wait result: {result}"
                ))
            });
        }
        Ok(Self(key))
    }
}

#[cfg(target_os = "windows")]
impl Drop for RegistryLock {
    fn drop(&mut self) {
        // SAFETY: this thread acquired the mutex with WaitForSingleObject.
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(self.0.0);
        }
    }
}

pub const VALUE_NAME: &str = "wcenter";
pub const RUN_VALUE_LIMIT: usize = 260;
#[cfg(any(target_os = "windows", test))]
const REGISTRY_ERROR_SUCCESS: u32 = 0;
#[cfg(any(target_os = "windows", test))]
const REGISTRY_ERROR_FILE_NOT_FOUND: u32 = 2;
#[cfg(any(target_os = "windows", test))]
const REGISTRY_ERROR_MORE_DATA: u32 = 234;
#[cfg(any(target_os = "windows", test))]
const REGISTRY_REG_SZ: u32 = 1;
#[cfg(target_os = "windows")]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(target_os = "windows")]
const LOCK_NAME: &str = r"Local\wcenter-windows-autostart";

pub struct WindowsAutostart<R> {
    registry: R,
    current_executable: Result<PathBuf, io::Error>,
}

#[cfg(target_os = "windows")]
pub struct CurrentUserRun;

impl<R> WindowsAutostart<R> {
    pub fn new(registry: R, current_executable: PathBuf) -> Self {
        Self {
            registry,
            current_executable: Ok(current_executable),
        }
    }

    pub fn from_current_executable(registry: R, current_executable: io::Result<PathBuf>) -> Self {
        Self {
            registry,
            current_executable,
        }
    }
}

#[cfg(target_os = "windows")]
impl WindowsAutostart<CurrentUserRun> {
    pub fn from_environment() -> Self {
        let current_executable = std::env::current_exe().and_then(|path| {
            if is_absolute_windows_path(&path) {
                Ok(path)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "current executable path is not absolute",
                ))
            }
        });
        Self::from_current_executable(CurrentUserRun, current_executable)
    }
}

#[cfg(target_os = "windows")]
impl RegistryEffect for CurrentUserRun {
    fn read(&self, value_name: &str) -> io::Result<Option<String>> {
        use std::ptr;

        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, RegOpenKeyExW, RegQueryValueExW,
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
        read_registry_value(|data, length, kind| {
            // SAFETY: `key` is open; `data` is null for the sizing query or
            // points to exactly `length` writable bytes.
            unsafe {
                RegQueryValueExW(
                    key.0,
                    name.as_ptr(),
                    ptr::null(),
                    kind,
                    data.map_or(ptr::null_mut(), |data| data.as_mut_ptr()),
                    length,
                )
            }
        })
    }

    fn compare_and_write(
        &self,
        value_name: &str,
        expected: Option<&str>,
        replacement: &str,
    ) -> io::Result<Result<(), ()>> {
        let _lock = RegistryLock::acquire()?;
        if self.read(value_name)?.as_deref() != expected {
            return Ok(Err(()));
        }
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
        let data = encode_utf16(replacement);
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
            Ok(Ok(()))
        } else {
            Err(io::Error::from_raw_os_error(result as i32))
        }
    }

    fn compare_and_delete(
        &self,
        value_name: &str,
        expected: Option<&str>,
    ) -> io::Result<Result<(), ()>> {
        let _lock = RegistryLock::acquire()?;
        if self.read(value_name)?.as_deref() != expected {
            return Ok(Err(()));
        }
        if expected.is_none() {
            return Ok(Ok(()));
        }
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
            return Ok(Ok(()));
        }
        if result != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        let key = RegistryKey(key);
        // SAFETY: the key is open and the value name is NUL-terminated.
        let result = unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
        if result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND {
            Ok(Ok(()))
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
        let current_executable = self.current_executable.as_ref().map_err(|error| {
            AutostartError::CurrentExecutable(io::Error::new(error.kind(), error.to_string()))
        })?;
        if !is_absolute_windows_path(current_executable) {
            return Err(AutostartError::ExecutableNotAbsolute(
                current_executable.clone(),
            ));
        }
        let previous = self.read_value()?;
        if let Some(command) = &previous {
            if parse_managed_command(command).is_none() {
                return Err(AutostartError::UnmanagedValue(VALUE_NAME.into()));
            }
        }
        let replacement = managed_command(current_executable);
        if replacement.chars().count() > RUN_VALUE_LIMIT {
            return Err(AutostartError::CommandTooLong);
        }
        let changed = self
            .registry
            .compare_and_write(VALUE_NAME, previous.as_deref(), &replacement)
            .map_err(|source| AutostartError::Registry {
                operation: "write",
                source,
            })?;
        if changed.is_err() {
            return Err(AutostartError::ConcurrentModification(VALUE_NAME.into()));
        }
        Ok(())
    }

    fn disable(&self) -> Result<(), AutostartError> {
        let previous = self.read_value()?;
        if let Some(command) = &previous {
            if parse_managed_command(command).is_none() {
                return Err(AutostartError::UnmanagedValue(VALUE_NAME.into()));
            }
        }
        let changed = self
            .registry
            .compare_and_delete(VALUE_NAME, previous.as_deref())
            .map_err(|source| AutostartError::Registry {
                operation: "delete",
                source,
            })?;
        if changed.is_err() {
            return Err(AutostartError::ConcurrentModification(VALUE_NAME.into()));
        }
        Ok(())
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

#[cfg(any(target_os = "windows", test))]
fn read_registry_value<F>(mut query: F) -> io::Result<Option<String>>
where
    F: FnMut(Option<&mut [u8]>, &mut u32, &mut u32) -> u32,
{
    let mut kind = REGISTRY_REG_SZ;
    let mut length = 0;
    let sizing_result = query(None, &mut length, &mut kind);
    match sizing_result {
        REGISTRY_ERROR_SUCCESS => {}
        REGISTRY_ERROR_FILE_NOT_FOUND => return Ok(None),
        error => return Err(io::Error::from_raw_os_error(error as i32)),
    }
    if kind != REGISTRY_REG_SZ {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "wcenter autostart value is not REG_SZ",
        ));
    }
    let mut bytes = vec![
        0;
        usize::try_from(length).map_err(|_| {
            io::Error::other("registry value size is not representable on this platform")
        })?
    ];
    loop {
        let mut data_length = u32::try_from(bytes.len())
            .map_err(|_| io::Error::other("registry value is too large"))?;
        let data = (!bytes.is_empty()).then_some(bytes.as_mut_slice());
        let result = query(data, &mut data_length, &mut kind);
        match result {
            REGISTRY_ERROR_SUCCESS => {
                if kind != REGISTRY_REG_SZ {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "wcenter autostart value is not REG_SZ",
                    ));
                }
                bytes.truncate(data_length as usize);
                return Ok(Some(decode_utf16(&bytes)?));
            }
            REGISTRY_ERROR_MORE_DATA => bytes.resize(data_length as usize, 0),
            REGISTRY_ERROR_FILE_NOT_FOUND => return Ok(None),
            error => return Err(io::Error::from_raw_os_error(error as i32)),
        }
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
    is_absolute_windows_path(&path).then_some(path)
}

fn is_absolute_windows_path(path: &Path) -> bool {
    if path.is_absolute() {
        return true;
    }
    let value = path.to_string_lossy();
    let bytes = value.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && matches!(bytes.get(2), Some(b'/' | b'\\'))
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

        fn compare_and_write(
            &self,
            value_name: &str,
            expected: Option<&str>,
            replacement: &str,
        ) -> io::Result<Result<(), ()>> {
            assert_eq!(value_name, VALUE_NAME);
            let mut value = self.value.lock().expect("registry mutex");
            if value.as_deref() != expected {
                return Ok(Err(()));
            }
            *value = Some(replacement.into());
            Ok(Ok(()))
        }

        fn compare_and_delete(
            &self,
            value_name: &str,
            expected: Option<&str>,
        ) -> io::Result<Result<(), ()>> {
            assert_eq!(value_name, VALUE_NAME);
            let mut value = self.value.lock().expect("registry mutex");
            if value.as_deref() != expected {
                return Ok(Err(()));
            }
            *value = None;
            Ok(Ok(()))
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
        let command = RegistryEffect::read(registry, VALUE_NAME)
            .expect("read registry")
            .expect("managed value");
        assert_eq!(
            command,
            format!("\"{}\" {WINDOWS_MANAGED_MARKER}", executable.display())
        );
        assert!(autostart.status().expect("autostart is enabled"));
        assert_eq!(
            RegistryEffect::read(registry, VALUE_NAME).expect("read registry"),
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
            RegistryEffect::read(&autostart.registry, VALUE_NAME).expect("read registry"),
            None
        );
    }

    #[test]
    fn enable_reports_a_failed_current_executable_lookup_instead_of_using_a_relative_path() {
        let autostart = WindowsAutostart::from_current_executable(
            MemoryRegistry::default(),
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "current executable unavailable",
            )),
        );

        assert!(matches!(
            autostart.enable(),
            Err(AutostartError::CurrentExecutable(error))
                if error.kind() == io::ErrorKind::NotFound
        ));
        assert_eq!(
            RegistryEffect::read(&autostart.registry, VALUE_NAME).expect("read registry"),
            None
        );
    }

    #[test]
    fn managed_command_rejects_a_drive_relative_path() {
        assert_eq!(
            parse_managed_command("\"C:relative\\wcenter.exe\" --wcenter-managed-autostart"),
            None
        );
    }

    #[test]
    fn enable_rejects_a_run_command_over_the_windows_limit_without_writing_it() {
        let executable = path_with_command_len(RUN_VALUE_LIMIT + 1);
        let autostart = WindowsAutostart::new(MemoryRegistry::default(), executable);

        assert!(matches!(
            autostart.enable(),
            Err(AutostartError::CommandTooLong)
        ));
        assert_eq!(
            RegistryEffect::read(&autostart.registry, VALUE_NAME).expect("read registry"),
            None
        );
    }

    #[test]
    fn enable_accepts_a_run_command_at_the_windows_limit() {
        let executable = path_with_command_len(RUN_VALUE_LIMIT);
        assert_eq!(
            managed_command(&executable).chars().count(),
            RUN_VALUE_LIMIT
        );
        let autostart = WindowsAutostart::new(MemoryRegistry::default(), executable);

        autostart.enable().expect("write a command at the limit");
    }

    #[derive(Default)]
    struct ChangingRegistry {
        value: std::sync::Mutex<Option<String>>,
        initial: Option<String>,
    }

    impl ChangingRegistry {
        fn with_initial(initial: Option<String>) -> Self {
            Self {
                value: std::sync::Mutex::new(initial.clone()),
                initial,
            }
        }
    }

    impl RegistryEffect for ChangingRegistry {
        fn read(&self, _value_name: &str) -> io::Result<Option<String>> {
            Ok(self.initial.clone())
        }

        fn compare_and_write(
            &self,
            _value_name: &str,
            _expected: Option<&str>,
            _replacement: &str,
        ) -> io::Result<Result<(), ()>> {
            *self.value.lock().expect("registry mutex") = Some("\"C:\\other.exe\" --flag".into());
            Ok(Err(()))
        }

        fn compare_and_delete(
            &self,
            _value_name: &str,
            _expected: Option<&str>,
        ) -> io::Result<Result<(), ()>> {
            Ok(Err(()))
        }
    }

    #[test]
    fn enable_reports_when_the_value_changes_between_inspection_and_write() {
        let temp = TemporaryDirectory::new("concurrent-write");
        let executable = temp.executable();
        let autostart = WindowsAutostart::new(ChangingRegistry::default(), executable.clone());

        assert!(matches!(
            autostart.enable(),
            Err(AutostartError::ConcurrentModification(value)) if value == VALUE_NAME
        ));
        assert_eq!(
            autostart
                .registry
                .value
                .lock()
                .expect("registry mutex")
                .as_deref(),
            Some("\"C:\\other.exe\" --flag")
        );
    }

    #[test]
    fn disable_reports_when_the_value_changes_before_delete() {
        let temp = TemporaryDirectory::new("concurrent-delete");
        let executable = temp.executable();
        let autostart = WindowsAutostart::new(
            ChangingRegistry::with_initial(Some(path_command(&executable))),
            executable,
        );

        assert!(matches!(
            autostart.disable(),
            Err(AutostartError::ConcurrentModification(value)) if value == VALUE_NAME
        ));
        assert!(
            autostart
                .registry
                .value
                .lock()
                .expect("registry mutex")
                .is_some()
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
    fn registry_size_query_success_still_performs_the_data_query() {
        let command = managed_command(Path::new(r"C:\Program Files\wcenter.exe"));
        let encoded = command
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let mut queries = 0;

        let read = read_registry_value(|data, length, kind| {
            queries += 1;
            *kind = REGISTRY_REG_SZ;
            match queries {
                1 => {
                    assert!(data.is_none(), "the sizing query must use a null buffer");
                    *length = encoded.len() as u32;
                    REGISTRY_ERROR_SUCCESS
                }
                2 => {
                    let data = data.expect("the data query must receive allocated storage");
                    assert_eq!(data.len(), encoded.len());
                    data.copy_from_slice(&encoded);
                    *length = encoded.len() as u32;
                    REGISTRY_ERROR_SUCCESS
                }
                _ => panic!("registry value required more than two queries"),
            }
        })
        .expect("read registry value");

        assert_eq!(read.as_deref(), Some(command.as_str()));
        assert_eq!(queries, 2);
    }

    #[test]
    fn registry_growing_value_is_retried_after_more_data() {
        let command = managed_command(Path::new(r"C:\Program Files\wcenter.exe"));
        let encoded = command
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let mut queries = 0;

        let read = read_registry_value(|data, length, kind| {
            queries += 1;
            *kind = REGISTRY_REG_SZ;
            match queries {
                1 => {
                    assert!(data.is_none());
                    *length = 8;
                    REGISTRY_ERROR_SUCCESS
                }
                2 => {
                    assert_eq!(data.expect("initial data buffer").len(), 8);
                    *length = encoded.len() as u32;
                    REGISTRY_ERROR_MORE_DATA
                }
                3 => {
                    let data = data.expect("resized data buffer");
                    data.copy_from_slice(&encoded);
                    *length = encoded.len() as u32;
                    REGISTRY_ERROR_SUCCESS
                }
                _ => panic!("unexpected registry query"),
            }
        })
        .expect("read registry value");

        assert_eq!(read.as_deref(), Some(command.as_str()));
        assert_eq!(queries, 3);
    }

    #[test]
    fn disable_removes_only_a_managed_value_and_is_idempotent() {
        let temp = TemporaryDirectory::new("disable");
        let executable = temp.executable();
        let autostart = WindowsAutostart::new(MemoryRegistry::default(), executable);
        autostart.enable().expect("enable autostart");

        autostart.disable().expect("disable autostart");
        assert_eq!(
            RegistryEffect::read(&autostart.registry, VALUE_NAME).expect("read registry"),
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

    fn path_with_command_len(command_len: usize) -> PathBuf {
        let fixed = 3 + WINDOWS_MANAGED_MARKER.chars().count();
        let path_len = command_len - fixed;
        PathBuf::from(format!(r"C:\{}", "x".repeat(path_len - 3)))
    }
}
