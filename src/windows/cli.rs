//! Windows command dispatch for state operations that do not require the
//! resident runtime.

use crate::application::{ApplicationService, AutostartRequest, Request, Response, ServiceError};
use crate::cli::{AutostartCommand, Command};
use crate::system::{MoveTarget, SystemError, WindowSystem};
#[cfg(target_os = "windows")]
use crate::windows::autostart::{CurrentUserRun, WindowsAutostart};
#[cfg(target_os = "windows")]
use crate::windows::diagnostics::WindowsDiagnostics;

#[derive(Debug, thiserror::Error)]
pub enum WindowsCliError {
    #[error("cannot access running wcenter daemon")]
    DaemonUnavailable,
    #[error("{0}")]
    Resident(String),
    #[error("Windows control runtime is not implemented")]
    ControlRuntimeUnavailable,
    #[error("{0}")]
    Service(#[from] ServiceError),
    #[error("autostart request returned an unexpected response")]
    UnexpectedResponse,
    #[error("autostart state remains off after enable")]
    EnableDidNotApply,
    #[error("autostart state remains on after disable")]
    DisableDidNotApply,
}

pub struct UnavailableWindowSystem;

impl WindowSystem for UnavailableWindowSystem {
    fn snapshot_current_window(&self) -> Result<Option<crate::system::CurrentWindow>, SystemError> {
        Err(windows_runtime_unavailable())
    }

    fn work_areas(&self) -> Result<crate::system::WorkAreaSnapshot, SystemError> {
        Err(windows_runtime_unavailable())
    }

    fn move_window_keep_size(&self, _window: u32, _target: MoveTarget) -> Result<(), SystemError> {
        Err(windows_runtime_unavailable())
    }
}

fn windows_runtime_unavailable() -> SystemError {
    SystemError::WindowSystem("Windows resident window runtime is unavailable".into())
}

pub fn execute(command: Command) -> Result<Option<String>, WindowsCliError> {
    match command {
        Command::Version => Ok(Some(format!("wcenter {}\n", env!("CARGO_PKG_VERSION")))),
        Command::Autostart(operation) => {
            #[cfg(not(target_os = "windows"))]
            {
                let _ = operation;
                Err(WindowsCliError::DaemonUnavailable)
            }
            #[cfg(target_os = "windows")]
            let service = ApplicationService::with_diagnostics(
                UnavailableWindowSystem,
                WindowsAutostart::<CurrentUserRun>::from_environment(),
                WindowsDiagnostics::from_environment(),
            );
            #[cfg(target_os = "windows")]
            process_autostart(&service, operation).map(Some)
        }
        Command::Start => crate::windows::runtime::run()
            .map(|()| None)
            .map_err(|error| WindowsCliError::Resident(error.to_string())),
        Command::Status => Err(WindowsCliError::DaemonUnavailable),
        Command::Pause | Command::Resume | Command::Quit => {
            Err(WindowsCliError::ControlRuntimeUnavailable)
        }
    }
}

pub fn process_autostart<W>(
    service: &ApplicationService<W>,
    operation: AutostartCommand,
) -> Result<String, WindowsCliError>
where
    W: WindowSystem,
{
    let (request, expected_value) = match operation {
        AutostartCommand::On => (AutostartRequest::On, Some(true)),
        AutostartCommand::Off => (AutostartRequest::Off, Some(false)),
        AutostartCommand::Status => (AutostartRequest::Status, None),
    };
    let Response::Autostart(autostart) = service.request(Request::Autostart(request))? else {
        return Err(WindowsCliError::UnexpectedResponse);
    };
    if expected_value.is_some_and(|expected| expected != autostart) {
        return Err(match expected_value {
            Some(true) => WindowsCliError::EnableDidNotApply,
            Some(false) => WindowsCliError::DisableDidNotApply,
            None => unreachable!("status has no expected applied state"),
        });
    }
    Ok(crate::cli::format_autostart(autostart))
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::application::ApplicationService;
    use crate::cli::{AutostartCommand, Command};
    use crate::effects::autostart::AutostartError;
    use crate::effects::diagnostics::NoopDiagnostics;
    use crate::windows::autostart::{RegistryEffect, VALUE_NAME, WindowsAutostart};

    use super::{UnavailableWindowSystem, WindowsCliError, execute, process_autostart};

    struct MemoryRegistry {
        value: Mutex<Option<Vec<u16>>>,
    }

    impl Default for MemoryRegistry {
        fn default() -> Self {
            Self {
                value: Mutex::new(None),
            }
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

    struct TemporaryDirectory(PathBuf);

    impl TemporaryDirectory {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "wcenter-windows-cli-{label}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("system clock after Unix epoch")
                    .as_nanos()
            ));
            std::fs::create_dir_all(&path).expect("create temporary directory");
            Self(path)
        }

        fn executable(&self) -> PathBuf {
            let path = self.0.join("wcenter.exe");
            std::fs::write(&path, "").expect("create executable");
            path
        }
    }

    impl Drop for TemporaryDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn status_without_a_resident_runtime_fails_without_fake_status_output() {
        assert!(matches!(
            execute(Command::Status),
            Err(WindowsCliError::DaemonUnavailable)
        ));
    }

    #[test]
    fn resident_start_has_a_dedicated_error_and_control_remains_unavailable() {
        assert!(matches!(
            WindowsCliError::Resident("shortcut conflict".into()),
            WindowsCliError::Resident(message) if message == "shortcut conflict"
        ));
        for command in [Command::Pause, Command::Resume, Command::Quit] {
            assert!(matches!(
                execute(command),
                Err(WindowsCliError::ControlRuntimeUnavailable)
            ));
        }
    }

    #[test]
    fn autostart_commands_use_the_service_port_and_render_the_existing_contract() {
        let temp = TemporaryDirectory::new("autostart");
        let executable = temp.executable();
        let service = ApplicationService::with_diagnostics(
            UnavailableWindowSystem,
            WindowsAutostart::new(MemoryRegistry::default(), executable),
            NoopDiagnostics,
        );

        assert_eq!(
            process_autostart(&service, AutostartCommand::Status)
                .expect("initial autostart status"),
            "autostart: off\n"
        );
        assert_eq!(
            process_autostart(&service, AutostartCommand::On).expect("enable autostart"),
            "autostart: on\n"
        );
        assert_eq!(
            process_autostart(&service, AutostartCommand::Status)
                .expect("enabled autostart status"),
            "autostart: on\n"
        );
        assert_eq!(
            process_autostart(&service, AutostartCommand::Off).expect("disable autostart"),
            "autostart: off\n"
        );
        assert_eq!(
            process_autostart(&service, AutostartCommand::Status)
                .expect("disabled autostart status"),
            "autostart: off\n"
        );
    }

    #[test]
    fn enable_reports_a_visible_conflict_when_another_writer_wins() {
        struct ConcurrentRegistry;

        impl RegistryEffect for ConcurrentRegistry {
            fn read(&self, _value_name: &str) -> io::Result<Option<Vec<u16>>> {
                Ok(None)
            }

            fn recheck_and_write(
                &self,
                _value_name: &str,
                _expected: Option<&[u16]>,
                _replacement: &[u16],
            ) -> io::Result<Result<(), ()>> {
                Ok(Err(()))
            }

            fn recheck_and_delete(
                &self,
                _value_name: &str,
                _expected: Option<&[u16]>,
            ) -> io::Result<Result<(), ()>> {
                Ok(Err(()))
            }
        }

        let temp = TemporaryDirectory::new("conflict");
        let service = ApplicationService::with_diagnostics(
            UnavailableWindowSystem,
            WindowsAutostart::new(ConcurrentRegistry, temp.executable()),
            NoopDiagnostics,
        );

        assert!(matches!(
            process_autostart(&service, AutostartCommand::On),
            Err(WindowsCliError::Service(
                crate::application::ServiceError::Autostart(
                    AutostartError::RegistryConflict(value)
                )
            )) if value == VALUE_NAME
        ));
    }

    #[test]
    fn enable_and_disable_failures_use_the_applied_state_outcome() {
        struct StateOnlyAutostart;

        impl crate::effects::autostart::Autostart for StateOnlyAutostart {
            fn status(&self) -> Result<bool, AutostartError> {
                Ok(true)
            }

            fn enable(&self) -> Result<(), AutostartError> {
                Ok(())
            }

            fn disable(&self) -> Result<(), AutostartError> {
                Ok(())
            }
        }

        let service = ApplicationService::with_diagnostics(
            UnavailableWindowSystem,
            StateOnlyAutostart,
            NoopDiagnostics,
        );
        assert!(matches!(
            process_autostart(&service, AutostartCommand::Off),
            Err(WindowsCliError::DisableDidNotApply)
        ));
    }
}
