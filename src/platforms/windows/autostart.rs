//! Managed current-user Autostart through a Windows Run value.

use std::io;
use std::path::{Path, PathBuf};

use crate::effects::autostart::{Autostart, AutostartError, WINDOWS_MANAGED_MARKER};
use crate::platforms::windows::path;

pub trait RegistryEffect: Send + Sync {
    fn read(&self, value_name: &str) -> io::Result<Option<Vec<u16>>>;

    /// Re-read and compare `value_name` with `expected` while holding the
    /// adapter's cross-process lock and, when equal, write `replacement`.
    fn recheck_and_write(
        &self,
        value_name: &str,
        expected: Option<&[u16]>,
        replacement: &[u16],
    ) -> io::Result<Result<(), ()>>;

    /// Re-read and compare `value_name` with `expected` under the adapter's
    /// cross-process lock and, when equal, delete it.
    fn recheck_and_delete(
        &self,
        value_name: &str,
        expected: Option<&[u16]>,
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
            if path::is_absolute(&path) {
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
    fn read(&self, value_name: &str) -> io::Result<Option<Vec<u16>>> {
        let _lock = RegistryLock::acquire()?;
        self.read_locked(value_name)
    }

    fn recheck_and_write(
        &self,
        value_name: &str,
        expected: Option<&[u16]>,
        replacement: &[u16],
    ) -> io::Result<Result<(), ()>> {
        let _lock = RegistryLock::acquire()?;
        if self.read_locked(value_name)?.as_deref() != expected {
            return Ok(Err(()));
        }
        self.write_locked(value_name, replacement)
    }

    fn recheck_and_delete(
        &self,
        value_name: &str,
        expected: Option<&[u16]>,
    ) -> io::Result<Result<(), ()>> {
        let _lock = RegistryLock::acquire()?;
        if self.read_locked(value_name)?.as_deref() != expected {
            return Ok(Err(()));
        }
        if expected.is_none() {
            return Ok(Ok(()));
        }
        self.delete_locked(value_name)
    }
}

#[cfg(target_os = "windows")]
impl CurrentUserRun {
    fn read_locked(&self, value_name: &str) -> io::Result<Option<Vec<u16>>> {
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

    fn write_locked(&self, value_name: &str, replacement: &[u16]) -> io::Result<Result<(), ()>> {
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
        let mut data = replacement.to_vec();
        data.push(0);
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

    fn delete_locked(&self, value_name: &str) -> io::Result<Result<(), ()>> {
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
        let Some(command) = self.read_registry_value()? else {
            return Ok(false);
        };
        let Some(path) = decode_managed_command(&command) else {
            return Err(AutostartError::UnmanagedValue(VALUE_NAME.into()));
        };
        Ok(path.exists())
    }

    fn enable(&self) -> Result<(), AutostartError> {
        let current_executable = self.current_executable.as_ref().map_err(|error| {
            AutostartError::CurrentExecutable(io::Error::new(error.kind(), error.to_string()))
        })?;
        if !path::is_absolute(current_executable) {
            return Err(AutostartError::ExecutableNotAbsolute(
                current_executable.clone(),
            ));
        }
        let previous_utf16 = self.read_registry_value()?;
        let previous = previous_utf16.as_deref().and_then(decode_managed_command);
        if previous_utf16.is_some() && previous.is_none() {
            return Err(AutostartError::UnmanagedValue(VALUE_NAME.into()));
        }
        let replacement = encode_managed_command(current_executable);
        if replacement.len() > RUN_VALUE_LIMIT {
            return Err(AutostartError::CommandTooLong);
        }
        let changed = self
            .registry
            .recheck_and_write(VALUE_NAME, previous_utf16.as_deref(), &replacement)
            .map_err(|source| AutostartError::Registry {
                operation: "write",
                source,
            })?;
        if changed.is_err() {
            return Err(AutostartError::RegistryConflict(VALUE_NAME.into()));
        }
        Ok(())
    }

    fn disable(&self) -> Result<(), AutostartError> {
        let previous = self.read_registry_value()?;
        if previous
            .as_deref()
            .is_some_and(|command| decode_managed_command(command).is_none())
        {
            return Err(AutostartError::UnmanagedValue(VALUE_NAME.into()));
        }
        let changed = self
            .registry
            .recheck_and_delete(VALUE_NAME, previous.as_deref())
            .map_err(|source| AutostartError::Registry {
                operation: "delete",
                source,
            })?;
        if changed.is_err() {
            return Err(AutostartError::RegistryConflict(VALUE_NAME.into()));
        }
        Ok(())
    }
}

impl<R: RegistryEffect> WindowsAutostart<R> {
    fn read_registry_value(&self) -> Result<Option<Vec<u16>>, AutostartError> {
        self.registry
            .read(VALUE_NAME)
            .map_err(|source| AutostartError::Registry {
                operation: "read",
                source,
            })
    }

    /// Removes only a Run value carrying the wcenter managed marker. This is
    /// the uninstall path, so an unrelated same-name value is deliberately
    /// preserved as a successful no-op instead of making MSI removal unsafe.
    pub fn remove_managed_value(&self) -> Result<ManagedCleanup, AutostartError> {
        let previous = match self.read_registry_value() {
            Ok(Some(value)) => value,
            Ok(None) => return Ok(ManagedCleanup::NoManagedValue),
            // A different registry type or malformed string cannot be our command.
            Err(AutostartError::Registry { source, .. })
                if source.kind() == io::ErrorKind::InvalidData =>
            {
                return Ok(ManagedCleanup::PreservedUnmanaged);
            }
            Err(error) => return Err(error),
        };
        let Some(managed_path) = decode_managed_command(&previous) else {
            return Ok(ManagedCleanup::PreservedUnmanaged);
        };
        if !same_path(&managed_path, &self.current_executable_path()?) {
            return Ok(ManagedCleanup::PreservedOtherManagedPath);
        }
        match self
            .registry
            .recheck_and_delete(VALUE_NAME, Some(&previous))
        {
            Ok(Ok(())) => Ok(ManagedCleanup::Removed),
            Ok(Err(())) => Ok(ManagedCleanup::PreservedBecauseChanged),
            Err(source) if source.kind() == io::ErrorKind::InvalidData => {
                Ok(ManagedCleanup::PreservedBecauseChanged)
            }
            Err(source) => Err(AutostartError::Registry {
                operation: "delete",
                source,
            }),
        }
    }

    fn current_executable_path(&self) -> Result<PathBuf, AutostartError> {
        match &self.current_executable {
            Ok(path) => Ok(path.clone()),
            Err(error) => Err(AutostartError::CurrentExecutable(io::Error::new(
                error.kind(),
                error.to_string(),
            ))),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedCleanup {
    NoManagedValue,
    Removed,
    PreservedUnmanaged,
    PreservedOtherManagedPath,
    PreservedBecauseChanged,
}

fn same_path(left: &Path, right: &Path) -> bool {
    path::same_windows_path(left, right)
}

#[cfg(any(target_os = "windows", test))]
fn read_registry_value<F>(mut query: F) -> io::Result<Option<Vec<u16>>>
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

fn encode_managed_command(current_executable: &Path) -> Vec<u16> {
    let mut command = Vec::new();
    command.push(u16::from(b'"'));
    for unit in path::path_units(current_executable) {
        if unit == u16::from(b'"') {
            command.push(unit);
        }
        command.push(unit);
    }
    command.push(u16::from(b'"'));
    command.push(u16::from(b' '));
    command.extend(WINDOWS_MANAGED_MARKER.encode_utf16());
    command
}

fn decode_managed_command(units: &[u16]) -> Option<PathBuf> {
    let rest = units.strip_prefix(&[u16::from(b'"')])?;
    let suffix = format!("\" {WINDOWS_MANAGED_MARKER}");
    let suffix = suffix.encode_utf16().collect::<Vec<_>>();
    if !rest.ends_with(&suffix) {
        return None;
    }
    let executable = &rest[..rest.len() - suffix.len()];
    let mut decoded = Vec::with_capacity(executable.len());
    let mut index = 0;
    while index < executable.len() {
        let unit = executable[index];
        if unit == u16::from(b'"') {
            let next = executable.get(index + 1).copied();
            if next != Some(unit) {
                return None;
            }
            index += 1;
        }
        decoded.push(unit);
        index += 1;
    }
    let path = PathBuf::from(path::from_wide(&decoded));
    path::is_absolute(&path).then_some(path)
}

#[cfg(target_os = "windows")]
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

#[cfg(any(target_os = "windows", test))]
fn decode_utf16(bytes: &[u8]) -> io::Result<Vec<u16>> {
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
    Ok(units
        .strip_suffix(&[0])
        .unwrap_or(units.as_slice())
        .to_vec())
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
        value: Mutex<Option<Vec<u16>>>,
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
        fn read(&self, value_name: &str) -> io::Result<Option<Vec<u16>>> {
            assert_eq!(value_name, VALUE_NAME);
            Ok(self.value.lock().expect("registry mutex").clone())
        }

        fn recheck_and_write(
            &self,
            value_name: &str,
            expected: Option<&[u16]>,
            replacement: &[u16],
        ) -> io::Result<Result<(), ()>> {
            assert_eq!(value_name, VALUE_NAME);
            let mut value = self.value.lock().expect("registry mutex");
            if value.as_deref() != expected {
                return Ok(Err(()));
            }
            *value = Some(replacement.to_vec());
            Ok(Ok(()))
        }

        fn recheck_and_delete(
            &self,
            value_name: &str,
            expected: Option<&[u16]>,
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
        assert_eq!(decode_managed_command(&command), Some(executable.clone()));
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
            Some(path_command(&executable).as_slice())
        );
    }

    #[test]
    fn unmanaged_same_name_value_is_never_overwritten_or_deleted() {
        let temp = TemporaryDirectory::new("unmanaged");
        let executable = temp.executable();
        let original = "\"C:\\unrelated.exe\" --flag";
        let registry = MemoryRegistry {
            value: Mutex::new(Some(original.encode_utf16().collect())),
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
            Some(original.encode_utf16().collect::<Vec<_>>().as_slice())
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
            Some(original.encode_utf16().collect::<Vec<_>>().as_slice())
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
            decode_managed_command(
                &"\"C:relative\\wcenter.exe\" --wcenter-managed-autostart"
                    .encode_utf16()
                    .collect::<Vec<_>>()
            ),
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
        assert_eq!(encode_managed_command(&executable).len(), RUN_VALUE_LIMIT);
        let autostart = WindowsAutostart::new(MemoryRegistry::default(), executable);

        autostart.enable().expect("write a command at the limit");
    }

    #[test]
    fn run_value_limit_counts_utf16_code_units_instead_of_scalars() {
        let executable = path_with_utf16_command_len(RUN_VALUE_LIMIT + 1);
        let command = encode_managed_command(&executable);
        assert_eq!(command.len(), RUN_VALUE_LIMIT + 1);
        assert!(decode_managed_command(&command).is_some());
        assert!(
            executable.to_string_lossy().chars().count() < RUN_VALUE_LIMIT,
            "a scalar count would incorrectly accept the command"
        );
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

    #[derive(Default)]
    struct ChangingRegistry {
        value: std::sync::Mutex<Option<Vec<u16>>>,
        initial: Option<Vec<u16>>,
        read_count: std::sync::atomic::AtomicUsize,
    }

    impl ChangingRegistry {
        fn with_initial(initial: Option<Vec<u16>>) -> Self {
            Self {
                value: std::sync::Mutex::new(initial.clone()),
                initial,
                read_count: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl RegistryEffect for ChangingRegistry {
        fn read(&self, _value_name: &str) -> io::Result<Option<Vec<u16>>> {
            if self
                .read_count
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                == 0
            {
                Ok(self.initial.clone())
            } else {
                Ok(self.value.lock().expect("registry mutex").clone())
            }
        }

        fn recheck_and_write(
            &self,
            _value_name: &str,
            _expected: Option<&[u16]>,
            _replacement: &[u16],
        ) -> io::Result<Result<(), ()>> {
            *self.value.lock().expect("registry mutex") =
                Some("\"C:\\other.exe\" --flag".encode_utf16().collect());
            Ok(Err(()))
        }

        fn recheck_and_delete(
            &self,
            _value_name: &str,
            _expected: Option<&[u16]>,
        ) -> io::Result<Result<(), ()>> {
            *self.value.lock().expect("registry mutex") =
                Some("\"C:\\other.exe\" --flag".encode_utf16().collect());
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
            Err(AutostartError::RegistryConflict(value)) if value == VALUE_NAME
        ));
        assert_eq!(
            autostart
                .registry
                .value
                .lock()
                .expect("registry mutex")
                .as_deref(),
            Some(
                "\"C:\\other.exe\" --flag"
                    .encode_utf16()
                    .collect::<Vec<_>>()
                    .as_slice()
            )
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
            Err(AutostartError::RegistryConflict(value)) if value == VALUE_NAME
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
        let command = encode_managed_command(Path::new(r"C:\Program Files\wcenter.exe"));
        let bytes = command
            .iter()
            .copied()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();

        assert_eq!(
            decode_managed_command(&decode_utf16(&bytes).expect("decode REG_SZ")),
            decode_managed_command(&command)
        );
        assert!(
            decode_utf16(&bytes[..bytes.len() - 1]).is_err(),
            "odd byte lengths are invalid"
        );
    }

    #[test]
    fn registry_size_query_success_still_performs_the_data_query() {
        let command = encode_managed_command(Path::new(r"C:\Program Files\wcenter.exe"));
        let encoded = command
            .iter()
            .copied()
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

        assert_eq!(read.as_deref(), Some(command.as_slice()));
        assert_eq!(queries, 2);
    }

    #[test]
    fn registry_growing_value_is_retried_after_more_data() {
        let command = encode_managed_command(Path::new(r"C:\Program Files\wcenter.exe"));
        let encoded = command
            .iter()
            .copied()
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

        assert_eq!(read.as_deref(), Some(command.as_slice()));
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
    fn uninstall_cleanup_removes_only_a_managed_value() {
        let temp = TemporaryDirectory::new("uninstall-managed");
        let executable = temp.executable();
        let autostart = WindowsAutostart::new(MemoryRegistry::default(), executable);
        autostart.enable().expect("enable autostart");

        assert_eq!(
            autostart
                .remove_managed_value()
                .expect("remove managed value"),
            ManagedCleanup::Removed
        );
        assert_eq!(
            RegistryEffect::read(&autostart.registry, VALUE_NAME).expect("read registry"),
            None
        );
        assert_eq!(
            autostart
                .remove_managed_value()
                .expect("cleanup is idempotent"),
            ManagedCleanup::NoManagedValue
        );
    }

    #[test]
    fn uninstall_preserves_other_registry_types_but_reports_access_errors() {
        struct ForeignValue(u32);
        impl RegistryEffect for ForeignValue {
            fn read(&self, _: &str) -> io::Result<Option<Vec<u16>>> {
                read_registry_value(|_, _, kind| {
                    *kind = 4; // REG_DWORD
                    self.0
                })
            }
            fn recheck_and_write(
                &self,
                _: &str,
                _: Option<&[u16]>,
                _: &[u16],
            ) -> io::Result<Result<(), ()>> {
                panic!("must not overwrite an unrelated value")
            }
            fn recheck_and_delete(&self, _: &str, _: Option<&[u16]>) -> io::Result<Result<(), ()>> {
                panic!("must not delete an unrelated value")
            }
        }
        let executable = PathBuf::from(r"C:\Programs\wcenter.exe");
        let foreign =
            WindowsAutostart::new(ForeignValue(REGISTRY_ERROR_SUCCESS), executable.clone());
        assert_eq!(
            foreign.remove_managed_value().unwrap(),
            ManagedCleanup::PreservedUnmanaged
        );
        assert!(foreign.enable().is_err());
        assert!(foreign.disable().is_err());
        let denied = WindowsAutostart::new(ForeignValue(5), executable);
        assert!(denied.remove_managed_value().is_err());
    }

    #[test]
    fn uninstall_cleanup_preserves_an_unmanaged_same_name_value() {
        let temp = TemporaryDirectory::new("uninstall-unmanaged");
        let executable = temp.executable();
        let original = "\"C:\\unrelated.exe\" --flag";
        let registry = MemoryRegistry {
            value: Mutex::new(Some(original.encode_utf16().collect())),
        };
        let autostart = WindowsAutostart::new(registry, executable);

        assert_eq!(
            autostart
                .remove_managed_value()
                .expect("preserve unrelated startup value"),
            ManagedCleanup::PreservedUnmanaged
        );
        assert_eq!(
            autostart
                .registry
                .value
                .lock()
                .expect("registry mutex")
                .as_deref(),
            Some(original.encode_utf16().collect::<Vec<_>>().as_slice())
        );
    }

    #[test]
    fn uninstall_cleanup_preserves_another_users_managed_path() {
        let temp = TemporaryDirectory::new("uninstall-other-user");
        let executable = temp.executable();
        let other_user = temp.0.join("OtherUser").join("wcenter.exe");
        let registry = MemoryRegistry {
            value: Mutex::new(Some(path_command(&other_user))),
        };
        let autostart = WindowsAutostart::new(registry, executable);

        assert_eq!(
            autostart
                .remove_managed_value()
                .expect("preserve another user's managed value"),
            ManagedCleanup::PreservedOtherManagedPath
        );
        assert_eq!(
            autostart
                .registry
                .value
                .lock()
                .expect("registry mutex")
                .as_deref(),
            Some(path_command(&other_user).as_slice())
        );
    }

    #[test]
    fn uninstall_cleanup_recognizes_windows_path_case_variants_as_the_same_install() {
        let executable =
            PathBuf::from(r"C:\Users\Alice\AppData\Local\Programs\wcenter\wcenter.exe");
        let stored = PathBuf::from(r"c:\users\alice\appdata\local\programs\wcenter\wcenter.exe");
        let registry = MemoryRegistry {
            value: Mutex::new(Some(path_command(&stored))),
        };
        let autostart = WindowsAutostart::new(registry, executable);

        assert_eq!(
            autostart
                .remove_managed_value()
                .expect("remove case-equivalent managed value"),
            ManagedCleanup::Removed
        );
    }

    #[test]
    fn uninstall_cleanup_recognizes_extended_path_from_canonicalized_install_dir() {
        let executable =
            PathBuf::from(r"\\?\C:\Users\Alice\AppData\Local\Programs\wcenter\wcenter.exe");
        let stored = PathBuf::from(r"C:\Users\Alice\AppData\Local\Programs\wcenter\wcenter.exe");
        let registry = MemoryRegistry {
            value: Mutex::new(Some(path_command(&stored))),
        };
        let autostart = WindowsAutostart::new(registry, executable);

        assert_eq!(
            autostart
                .remove_managed_value()
                .expect("remove extended-path managed value"),
            ManagedCleanup::Removed
        );
    }

    #[test]
    fn uninstall_cleanup_does_not_delete_a_value_changed_after_inspection() {
        let temp = TemporaryDirectory::new("uninstall-race");
        let executable = temp.executable();
        let autostart = WindowsAutostart::new(
            ChangingRegistry::with_initial(Some(path_command(&executable))),
            executable,
        );

        assert_eq!(
            autostart
                .remove_managed_value()
                .expect("preserve raced value"),
            ManagedCleanup::PreservedBecauseChanged
        );
        assert_eq!(
            autostart
                .registry
                .value
                .lock()
                .expect("registry mutex")
                .as_deref(),
            Some(
                "\"C:\\other.exe\" --flag"
                    .encode_utf16()
                    .collect::<Vec<_>>()
                    .as_slice()
            )
        );
    }

    #[test]
    fn managed_command_round_trips_spaces_and_quotes() {
        let current = std::env::temp_dir().join("a\"b\\wcenter.exe");
        let command = encode_managed_command(&current);
        assert_eq!(decode_managed_command(&command), Some(current));
        assert_eq!(
            decode_managed_command(
                &"\"relative.exe\" --wcenter-managed-autostart"
                    .encode_utf16()
                    .collect::<Vec<_>>()
            ),
            None
        );
        assert_eq!(
            decode_managed_command(
                &"\"C:\\wcenter.exe\" --other"
                    .encode_utf16()
                    .collect::<Vec<_>>()
            ),
            None
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn managed_command_round_trips_a_non_unicode_executable_path() {
        use std::os::windows::ffi::OsStringExt;

        let mut units = r"C:\Program Files\".encode_utf16().collect::<Vec<_>>();
        units.extend([0xD800, b'w' as u16]);
        units.extend(r"\wcenter.exe".encode_utf16());
        let current = PathBuf::from(std::ffi::OsString::from_wide(&units));
        let command = encode_managed_command(&current);
        let stored = command
            .iter()
            .copied()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let decoded = decode_utf16(&stored).expect("decode REG_SZ");

        assert_eq!(decoded, command);
        assert_eq!(decode_managed_command(&decoded), Some(current));
    }

    fn path_command(path: &Path) -> Vec<u16> {
        encode_managed_command(path)
    }

    fn path_with_command_len(command_len: usize) -> PathBuf {
        let fixed = 3 + WINDOWS_MANAGED_MARKER.encode_utf16().count();
        let path_len = command_len - fixed;
        PathBuf::from(format!(r"C:\{}", "x".repeat(path_len - 3)))
    }

    fn path_with_utf16_command_len(command_len: usize) -> PathBuf {
        let fixed = 3 + WINDOWS_MANAGED_MARKER.encode_utf16().count();
        let mut path = String::from(r"C:\");
        path.push('\u{1F600}');
        let path_len = command_len - fixed;
        assert!(path_len > 3);
        path.push_str(&"x".repeat(path_len - path.encode_utf16().count()));
        PathBuf::from(path)
    }
}
