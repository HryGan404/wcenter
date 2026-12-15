//! Windows command dispatch for state operations that do not require the
//! resident runtime.

use crate::application::AutostartRequest;
use crate::cli::{AutostartCommand, Command};
use crate::system::{MoveTarget, SystemError, WindowSystem};
#[derive(Debug, thiserror::Error)]
pub enum WindowsCliError {
    #[error("{0}")]
    Resident(String),
    #[error("cannot identify the current Windows user session: {0}")]
    InstanceIdentity(#[source] std::io::Error),
    #[error(transparent)]
    Control(#[from] crate::platforms::windows::control::ControlClientError),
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
        Command::Help => Ok(Some(format!("{}\n", crate::cli::USAGE))),
        Command::Autostart(operation) => control(match operation {
            AutostartCommand::On => {
                crate::platforms::windows::control::ControlRequest::Autostart(AutostartRequest::On)
            }
            AutostartCommand::Off => {
                crate::platforms::windows::control::ControlRequest::Autostart(AutostartRequest::Off)
            }
            AutostartCommand::Status => {
                crate::platforms::windows::control::ControlRequest::Autostart(
                    AutostartRequest::Status,
                )
            }
        }),
        Command::Start => crate::platforms::windows::runtime::run()
            .map(|()| None)
            .map_err(|error| WindowsCliError::Resident(error.to_string())),
        Command::Pause => control(crate::platforms::windows::control::ControlRequest::Pause),
        Command::Resume => control(crate::platforms::windows::control::ControlRequest::Resume),
        Command::Status => control(crate::platforms::windows::control::ControlRequest::Status),
        Command::Quit => control(crate::platforms::windows::control::ControlRequest::Quit),
    }
}

#[cfg(target_os = "windows")]
fn control(
    request: crate::platforms::windows::control::ControlRequest,
) -> Result<Option<String>, WindowsCliError> {
    let test_suffix = crate::platforms::windows::runtime::control_only_suffix();
    let names = match test_suffix.as_deref() {
        Some(suffix) => {
            crate::platforms::windows::control::native_instance_names_with_suffix(Some(suffix))
        }
        None => crate::platforms::windows::control::native_instance_names(),
    }
    .map_err(WindowsCliError::InstanceIdentity)?;
    let output = crate::platforms::windows::control::request_with(
        &crate::platforms::windows::control::NamedPipeTransport::new(),
        &names,
        request,
    )?;
    Ok((!output.is_empty()).then_some(output))
}

#[cfg(not(target_os = "windows"))]
fn control(
    _request: crate::platforms::windows::control::ControlRequest,
) -> Result<Option<String>, WindowsCliError> {
    Err(WindowsCliError::Control(
        crate::platforms::windows::control::ControlClientError::DaemonUnavailable,
    ))
}

#[cfg(any(target_os = "windows", test))]
pub fn dispatch_control<T: crate::platforms::windows::control::ControlTransport>(
    transport: &T,
    names: &crate::platforms::windows::control::InstanceNames,
    request: crate::platforms::windows::control::ControlRequest,
) -> Result<Option<String>, WindowsCliError> {
    let output = crate::platforms::windows::control::request_with(transport, names, request)?;
    Ok((!output.is_empty()).then_some(output))
}

#[cfg(test)]
mod tests {
    use std::io;

    use crate::application::AutostartRequest;
    use crate::cli::{AutostartCommand, Command};

    use super::{WindowsCliError, execute};

    #[test]
    fn status_without_a_resident_runtime_fails_without_fake_status_output() {
        assert!(matches!(
            execute(Command::Status),
            Err(WindowsCliError::Control(
                crate::platforms::windows::control::ControlClientError::DaemonUnavailable
            ))
        ));
    }

    #[test]
    fn autostart_controls_require_the_resident_daemon_instead_of_local_registry_access() {
        for operation in [
            AutostartCommand::On,
            AutostartCommand::Off,
            AutostartCommand::Status,
        ] {
            assert!(matches!(
                execute(Command::Autostart(operation)),
                Err(WindowsCliError::Control(
                    crate::platforms::windows::control::ControlClientError::DaemonUnavailable
                ))
            ));
        }
    }

    #[test]
    fn resident_start_has_a_dedicated_error_and_controls_require_a_daemon() {
        assert!(matches!(
            WindowsCliError::Resident("shortcut conflict".into()),
            WindowsCliError::Resident(message) if message == "shortcut conflict"
        ));
        for command in [Command::Pause, Command::Resume, Command::Quit] {
            assert!(matches!(
                execute(command),
                Err(WindowsCliError::Control(
                    crate::platforms::windows::control::ControlClientError::DaemonUnavailable
                ))
            ));
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn pipe_control_maps_each_public_command_to_the_internal_request() {
        use crate::platforms::windows::control::{
            ControlRequest, InstanceNames, NamedPipeTransport,
        };

        let names = InstanceNames {
            singleton: r"Local\test.mutex".into(),
            pipe: r"\\.\pipe\Local\test.control".into(),
        };
        for (request, response, expected) in [
            (
                ControlRequest::Pause,
                b"OK\n".as_slice(),
                Some(String::new()),
            ),
            (
                ControlRequest::Resume,
                b"OK\n".as_slice(),
                Some(String::new()),
            ),
            (
                ControlRequest::Quit,
                b"OK\n".as_slice(),
                Some(String::new()),
            ),
            (
                ControlRequest::Status,
                b"OK\nrunning (active)\ntrigger: Ctrl+Alt+C\nautostart: on\n",
                Some("running (active)\ntrigger: Ctrl+Alt+C\nautostart: on\n".to_string()),
            ),
        ] {
            let transport = NamedPipeTransport::with_response(response.to_vec());
            assert_eq!(
                super::dispatch_control(&transport, &names, request)
                    .expect("control command succeeds"),
                expected
            );
        }
    }

    #[test]
    fn autostart_wire_response_is_rendered_exactly() {
        let names = crate::platforms::windows::control::InstanceNames {
            singleton: r"Local\test.mutex".into(),
            pipe: r"\\.\pipe\Local\test.control".into(),
        };
        for (request, response, expected) in [
            (
                crate::platforms::windows::control::ControlRequest::Autostart(AutostartRequest::On),
                b"OK\nautostart: on\n".as_slice(),
                "autostart: on\n",
            ),
            (
                crate::platforms::windows::control::ControlRequest::Autostart(
                    AutostartRequest::Off,
                ),
                b"OK\nautostart: off\n".as_slice(),
                "autostart: off\n",
            ),
            (
                crate::platforms::windows::control::ControlRequest::Autostart(
                    AutostartRequest::Status,
                ),
                b"OK\nautostart: off\n".as_slice(),
                "autostart: off\n",
            ),
        ] {
            let transport = RecordingTransport {
                response: response.to_vec(),
            };
            assert_eq!(
                super::dispatch_control(&transport, &names, request).expect("autostart via pipe"),
                Some(expected.into())
            );
        }
    }

    #[test]
    fn production_control_uses_the_shared_production_suffix() {
        let production =
            crate::platforms::windows::control::runtime_instance_names("S-1-5-21-1", 2, None)
                .expect("production names");
        assert!(production.singleton.ends_with(".session-2.prod.mutex"));
        assert!(production.pipe.ends_with(".session-2.prod.control"));
    }

    #[test]
    fn daemon_operation_failure_remains_a_cli_failure() {
        let names = crate::platforms::windows::control::InstanceNames {
            singleton: r"Local\test.mutex".into(),
            pipe: r"\\.\pipe\Local\test.control".into(),
        };
        let transport = RecordingTransport {
            response: b"ERR\n".to_vec(),
        };

        assert!(matches!(
            super::dispatch_control(
                &transport,
                &names,
                crate::platforms::windows::control::ControlRequest::Autostart(AutostartRequest::On),
            ),
            Err(WindowsCliError::Control(
                crate::platforms::windows::control::ControlClientError::OperationFailed
            ))
        ));
    }

    struct RecordingTransport {
        response: Vec<u8>,
    }

    impl crate::platforms::windows::control::ControlTransport for RecordingTransport {
        fn call(&self, _: &str, _: &[u8]) -> io::Result<Vec<u8>> {
            Ok(self.response.clone())
        }
    }
}
