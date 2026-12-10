use std::process::ExitCode;

use wcenter::cli::{self, Command, ParseError};
use wcenter::control;
use wcenter::daemon::{self, Startup, StartupError};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(ExitCodeValue::InvalidArguments) => ExitCode::from(2),
        Err(ExitCodeValue::Failure(error)) => {
            wcenter::logging::diagnostic(&error);
            ExitCode::from(1)
        }
    }
}

enum ExitCodeValue {
    InvalidArguments,
    Failure(String),
}

fn run() -> Result<(), ExitCodeValue> {
    let command = cli::parse(std::env::args_os()).map_err(|ParseError::InvalidArguments| {
        eprintln!("{}", cli::USAGE);
        ExitCodeValue::InvalidArguments
    })?;
    match command {
        Command::Start => match daemon::start() {
            Ok(Startup::AlreadyRunning) => {
                println!("wcenter is already running");
                Ok(())
            }
            Ok(Startup::Started(resident)) => {
                daemon::run(resident).map_err(|error| ExitCodeValue::Failure(error.to_string()))
            }
            Err(StartupError::Control(error)) if error.to_string().contains("already running") => {
                println!("wcenter is already running");
                Ok(())
            }
            Err(error) => Err(ExitCodeValue::Failure(error.to_string())),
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
        .map_err(|error| ExitCodeValue::Failure(error.to_string()))
}

fn call_status() -> Result<(), ExitCodeValue> {
    let call = control::call_control("Status")
        .map_err(|error| ExitCodeValue::Failure(error.to_string()))?;
    let (state, autostart) = call.get2::<&str, bool>();
    let state = state.ok_or_else(|| {
        ExitCodeValue::Failure("status response did not contain an instance state".into())
    })?;
    let autostart = autostart.ok_or_else(|| {
        ExitCodeValue::Failure("status response did not contain autostart state".into())
    })?;
    print!("{}", cli::format_status(state, autostart));
    Ok(())
}

fn call_autostart(operation: cli::AutostartCommand) -> Result<(), ExitCodeValue> {
    let (member, expected_value) = match operation {
        cli::AutostartCommand::On => ("EnableAutostart", Some(true)),
        cli::AutostartCommand::Off => ("DisableAutostart", Some(false)),
        cli::AutostartCommand::Status => ("AutostartStatus", None),
    };
    let call =
        control::call_control(member).map_err(|error| ExitCodeValue::Failure(error.to_string()))?;
    let autostart = call.get1::<bool>().ok_or_else(|| {
        ExitCodeValue::Failure("autostart response did not contain the actual state".into())
    })?;
    if expected_value.is_some_and(|expected| expected != autostart) {
        return Err(ExitCodeValue::Failure(
            "autostart operation did not reach the requested state".into(),
        ));
    }
    print!("{}", cli::format_autostart(autostart));
    Ok(())
}
