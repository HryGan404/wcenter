#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::process::ExitCode;

#[cfg(target_os = "linux")]
use wcenter::application::AutostartRequest;
use wcenter::cli::{self, Command, ParseError};
#[cfg(target_os = "linux")]
use wcenter::control;
#[cfg(target_os = "linux")]
use wcenter::daemon::{self, Startup};
#[cfg(target_os = "windows")]
use wcenter::platform;

fn main() -> ExitCode {
    #[cfg(target_os = "windows")]
    if std::env::var_os(wcenter::windows::installer::HELPER_ACTION_ENV).is_some() {
        return ExitCode::from(wcenter::windows::installer::helper_main() as u8);
    }

    #[cfg(target_os = "windows")]
    attach_parent_console();

    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(ExitCodeValue::InvalidArguments) => ExitCode::from(2),
        Err(ExitCodeValue::Failure {
            message,
            already_diagnosed,
        }) => {
            if !already_diagnosed {
                report_diagnostic(&message);
            }
            ExitCode::from(1)
        }
    }
}

#[cfg(target_os = "windows")]
fn attach_parent_console() {
    use std::ptr;

    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetStdHandle,
    };

    // SAFETY: this only attaches to an existing terminal. Explorer/Autostart
    // launches fail harmlessly and retain the hidden GUI subsystem.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
        for handle in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let existing = GetStdHandle(handle);
            if existing.is_null() || existing == INVALID_HANDLE_VALUE {
                let name = match handle {
                    STD_INPUT_HANDLE => "CONIN$\0".encode_utf16().collect::<Vec<_>>(),
                    _ => "CONOUT$\0".encode_utf16().collect::<Vec<_>>(),
                };
                let device = CreateFileW(
                    name.as_ptr(),
                    if handle == STD_INPUT_HANDLE {
                        0x8000_0000
                    } else {
                        0x4000_0000
                    },
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    ptr::null(),
                    OPEN_EXISTING,
                    0,
                    ptr::null_mut(),
                );
                if device != INVALID_HANDLE_VALUE {
                    SetStdHandle(handle, device);
                }
            }
        }
    }
}

enum ExitCodeValue {
    InvalidArguments,
    Failure {
        message: String,
        already_diagnosed: bool,
    },
}

#[cfg(target_os = "linux")]
fn report_diagnostic(message: &str) {
    wcenter::logging::diagnostic(message);
}

#[cfg(target_os = "windows")]
fn report_diagnostic(message: &str) {
    eprintln!("{message}");
}

fn parse_command() -> Result<Command, ExitCodeValue> {
    cli::parse(std::env::args_os()).map_err(|ParseError::InvalidArguments| {
        eprintln!("{}", cli::USAGE);
        ExitCodeValue::InvalidArguments
    })
}

#[cfg(target_os = "linux")]
fn run() -> Result<(), ExitCodeValue> {
    run_linux(parse_command()?)
}

#[cfg(target_os = "windows")]
fn run() -> Result<(), ExitCodeValue> {
    debug_assert_eq!(platform::native_platform(), platform::Platform::Windows);
    run_windows(parse_command()?)
}

#[cfg(target_os = "linux")]
fn run_linux(command: Command) -> Result<(), ExitCodeValue> {
    match command {
        Command::Version => {
            println!("wcenter {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::Start => match daemon::start() {
            Ok(Startup::AlreadyRunning) => {
                println!("wcenter is already running");
                Ok(())
            }
            Ok(Startup::Started(resident)) => {
                daemon::run(resident).map_err(|error| ExitCodeValue::Failure {
                    message: error.error.to_string(),
                    already_diagnosed: error.diagnosed,
                })
            }
            Err(error) => Err(ExitCodeValue::Failure {
                message: error.error.to_string(),
                already_diagnosed: error.diagnosed,
            }),
        },
        Command::Pause => call_control("Pause"),
        Command::Resume => call_control("Resume"),
        Command::Status => call_status(),
        Command::Quit => call_control("Quit"),
        Command::Autostart(operation) => call_autostart(operation),
    }
}

#[cfg(target_os = "windows")]
fn run_windows(command: Command) -> Result<(), ExitCodeValue> {
    match wcenter::windows::cli::execute(command) {
        Ok(Some(output)) => {
            print!("{output}");
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(error) => Err(ExitCodeValue::Failure {
            message: error.to_string(),
            already_diagnosed: false,
        }),
    }
}

#[cfg(target_os = "linux")]
fn call_control(member: &str) -> Result<(), ExitCodeValue> {
    control::call_control(member)
        .map(|_| ())
        .map_err(|error| ExitCodeValue::Failure {
            message: error.to_string(),
            already_diagnosed: false,
        })
}

#[cfg(target_os = "linux")]
fn call_status() -> Result<(), ExitCodeValue> {
    let call = control::call_control("Status").map_err(|error| ExitCodeValue::Failure {
        message: error.to_string(),
        already_diagnosed: false,
    })?;
    let (state, autostart) = call.get2::<&str, bool>();
    let state = state.ok_or_else(|| ExitCodeValue::Failure {
        message: "status response did not contain an instance state".into(),
        already_diagnosed: false,
    })?;
    let autostart = autostart.ok_or_else(|| ExitCodeValue::Failure {
        message: "status response did not contain autostart state".into(),
        already_diagnosed: false,
    })?;
    print!("{}", cli::format_status(state, autostart));
    Ok(())
}

#[cfg(target_os = "linux")]
fn call_autostart(operation: cli::AutostartCommand) -> Result<(), ExitCodeValue> {
    let (request, expected_value) = match operation {
        cli::AutostartCommand::On => (AutostartRequest::On, Some(true)),
        cli::AutostartCommand::Off => (AutostartRequest::Off, Some(false)),
        cli::AutostartCommand::Status => (AutostartRequest::Status, None),
    };
    let member = control::autostart_member(request);
    let call = control::call_control(member).map_err(|error| ExitCodeValue::Failure {
        message: error.to_string(),
        already_diagnosed: false,
    })?;
    let autostart = call.get1::<bool>().ok_or_else(|| ExitCodeValue::Failure {
        message: "autostart response did not contain the actual state".into(),
        already_diagnosed: false,
    })?;
    if expected_value.is_some_and(|expected| expected != autostart) {
        return Err(ExitCodeValue::Failure {
            message: "autostart operation did not reach the requested state".into(),
            already_diagnosed: false,
        });
    }
    print!("{}", cli::format_autostart(autostart));
    Ok(())
}
