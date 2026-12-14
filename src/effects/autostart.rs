use std::io;
use std::path::PathBuf;

pub const WINDOWS_MANAGED_MARKER: &str = "--wcenter-managed-autostart";

#[derive(Debug, thiserror::Error)]
pub enum AutostartError {
    #[error("cannot determine the autostart configuration path: {0}")]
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
    #[error("current executable path cannot be represented in an autostart entry")]
    ExecutableUnrepresentable,
    #[error("autostart entry already exists and is not managed by wcenter: {}", .0.display())]
    Unmanaged(PathBuf),
    #[error("autostart value already exists and is not managed by wcenter: {0}")]
    UnmanagedValue(String),
    #[error("autostart value changed outside wcenter and was not modified: {0}")]
    RegistryConflict(String),
    #[error("autostart command exceeds the Windows Run value limit of 260 UTF-16 code units")]
    CommandTooLong,
    #[error("autostart entry is not a regular file: {}", .0.display())]
    NonRegular(PathBuf),
    #[error("cannot {operation} autostart entry {}: {source}", path.display())]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot {operation} Windows autostart value: {source}")]
    Registry {
        operation: &'static str,
        #[source]
        source: io::Error,
    },
}

/// Autostart effects. The service does not retain intent separately from the
/// Platform's actual managed configuration state.
pub trait Autostart {
    fn status(&self) -> Result<bool, AutostartError>;
    fn enable(&self) -> Result<(), AutostartError>;
    fn disable(&self) -> Result<(), AutostartError>;
}

impl<T> Autostart for std::sync::Arc<T>
where
    T: Autostart + ?Sized,
{
    fn status(&self) -> Result<bool, AutostartError> {
        (**self).status()
    }

    fn enable(&self) -> Result<(), AutostartError> {
        (**self).enable()
    }

    fn disable(&self) -> Result<(), AutostartError> {
        (**self).disable()
    }
}
