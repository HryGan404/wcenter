//! Public command-line adapter.

use std::ffi::OsString;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutostartCommand {
    On,
    Off,
    Status,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    Version,
    Help,
    Start,
    Pause,
    Resume,
    Status,
    Quit,
    Autostart(AutostartCommand),
}

#[derive(Debug, Eq, PartialEq)]
pub enum ParseError {
    InvalidArguments,
}

pub fn parse<I, S>(args: I) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let args: Vec<String> = args
        .into_iter()
        .map(Into::into)
        .map(|arg| arg.to_string_lossy().into_owned())
        .skip(1)
        .collect();
    match args.as_slice() {
        [flag] if flag == "--version" => Ok(Command::Version),
        [flag] if flag == "--help" || flag == "-h" => Ok(Command::Help),
        [flag] if is_windows_managed_marker(flag) => Ok(Command::Start),
        [] => Ok(Command::Start),
        [command] => match command.as_str() {
            "pause" => Ok(Command::Pause),
            "resume" => Ok(Command::Resume),
            "status" => Ok(Command::Status),
            "quit" => Ok(Command::Quit),
            _ => Err(ParseError::InvalidArguments),
        },
        [command, operation] if command == "autostart" => match operation.as_str() {
            "on" => Ok(Command::Autostart(AutostartCommand::On)),
            "off" => Ok(Command::Autostart(AutostartCommand::Off)),
            "status" => Ok(Command::Autostart(AutostartCommand::Status)),
            _ => Err(ParseError::InvalidArguments),
        },
        _ => Err(ParseError::InvalidArguments),
    }
}

fn is_windows_managed_marker(argument: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        argument == crate::effects::autostart::WINDOWS_MANAGED_MARKER
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = argument;
        false
    }
}

pub fn format_status(state: &str, autostart: bool) -> String {
    format!(
        "running ({state})\ntrigger: {}\nautostart: {}\n",
        crate::application::TRIGGER_LABEL,
        if autostart { "on" } else { "off" }
    )
}

pub fn format_autostart(autostart: bool) -> String {
    format!("autostart: {}\n", on_off(autostart))
}

fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

pub const USAGE: &str = "usage: wcenter [--help|-h|--version|pause|resume|status|quit] | wcenter autostart on|off|status";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_cli_accepts_only_supported_entry_forms() {
        assert_eq!(parse(["wcenter", "--version"]), Ok(Command::Version));
        assert_eq!(parse(["wcenter", "--help"]), Ok(Command::Help));
        assert_eq!(parse(["wcenter", "-h"]), Ok(Command::Help));
        assert_eq!(parse(["wcenter"]), Ok(Command::Start));
        assert_eq!(parse(["wcenter", "pause"]), Ok(Command::Pause));
        assert_eq!(parse(["wcenter", "resume"]), Ok(Command::Resume));
        assert_eq!(parse(["wcenter", "status"]), Ok(Command::Status));
        assert_eq!(parse(["wcenter", "quit"]), Ok(Command::Quit));
        assert_eq!(
            parse(["wcenter", "autostart", "status"]),
            Ok(Command::Autostart(AutostartCommand::Status))
        );
        assert_eq!(
            parse(["wcenter", "center"]),
            Err(ParseError::InvalidArguments)
        );
        assert_eq!(
            parse(["wcenter", "autostart"]),
            Err(ParseError::InvalidArguments)
        );
        assert_eq!(
            parse(["wcenter", "status", "extra"]),
            Err(ParseError::InvalidArguments)
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn managed_autostart_marker_requests_a_normal_start() {
        assert_eq!(
            parse(["wcenter", crate::effects::autostart::WINDOWS_MANAGED_MARKER]),
            Ok(Command::Start)
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn managed_autostart_marker_is_not_part_of_the_public_cli() {
        assert_eq!(
            parse(["wcenter", crate::effects::autostart::WINDOWS_MANAGED_MARKER]),
            Err(ParseError::InvalidArguments)
        );
    }

    #[test]
    fn status_has_the_fixed_three_line_contract() {
        assert_eq!(
            format_status("paused", true),
            "running (paused)\ntrigger: Ctrl+Alt+C\nautostart: on\n"
        );
    }

    #[test]
    fn autostart_output_is_derived_from_actual_state() {
        assert_eq!(format_autostart(true), "autostart: on\n");
        assert_eq!(format_autostart(false), "autostart: off\n");
    }
}
