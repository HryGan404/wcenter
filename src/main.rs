use std::process::ExitCode;

use wcenter::application::AutostartRequest;
use wcenter::cli::{self, Command, ParseError};
use wcenter::control;
use wcenter::daemon::{self, Startup};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(ExitCodeValue::InvalidArguments) => ExitCode::from(2),
        Err(ExitCodeValue::Failure {
            message,
            already_diagnosed,
        }) => {
            if !already_diagnosed {
                wcenter::logging::diagnostic(&message);
            }
            ExitCode::from(1)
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

fn run() -> Result<(), ExitCodeValue> {
    let command = cli::parse(std::env::args_os()).map_err(|ParseError::InvalidArguments| {
        wcenter::logging::stderr_diagnostic(cli::USAGE);
        ExitCodeValue::InvalidArguments
    })?;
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

fn call_control(member: &str) -> Result<(), ExitCodeValue> {
    control::call_control(member)
        .map(|_| ())
        .map_err(|error| ExitCodeValue::Failure {
            message: error.to_string(),
            already_diagnosed: false,
        })
}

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
