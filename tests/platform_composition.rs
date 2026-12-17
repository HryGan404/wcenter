use wcenter::platforms::native;

#[cfg(target_os = "windows")]
#[test]
fn native_entry_dispatches_to_the_windows_cli() {
    use wcenter::cli::Command;
    use wcenter::platforms::windows::cli::WindowsCliError;

    let output: Result<_, WindowsCliError> = native::cli::execute(Command::Version);
    assert_eq!(
        output.unwrap(),
        Some(format!("wcenter {}\n", env!("CARGO_PKG_VERSION")))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn native_entry_uses_the_linux_daemon_and_session_bus() {
    use wcenter::application::AutostartRequest;
    use wcenter::platforms::linux::daemon;

    let _: fn() -> Result<daemon::Startup, daemon::StartupFailure> = native::daemon::start;
    let _: fn(daemon::Resident) -> Result<(), daemon::RuntimeFailure> = native::daemon::run;
    assert_eq!(
        native::control::autostart_member(AutostartRequest::Status),
        "AutostartStatus"
    );
}
