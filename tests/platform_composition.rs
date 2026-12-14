use wcenter::platform::{
    AutostartRuntime, ControlRuntime, DiagnosticsRuntime, Platform, PlatformComposition,
    ProcessRuntime, ProviderStart, StartupCapability, TrayRuntime, WindowSystemRuntime,
    choose_platform, start, startup_capability,
};

#[test]
fn linux_composition_selects_the_x11_and_session_dbus_runtime() {
    assert_eq!(
        choose_platform(Platform::Linux),
        PlatformComposition {
            platform: Platform::Linux,
            window_system: WindowSystemRuntime::X11,
            process: ProcessRuntime::Unix,
            control: ControlRuntime::SessionDbus,
            tray: TrayRuntime::StatusNotifier,
            diagnostics: DiagnosticsRuntime::UnixFile,
            autostart: AutostartRuntime::Xdg,
        }
    );
}

#[test]
fn windows_placeholder_selects_no_unix_runtime_components() {
    assert_eq!(
        choose_platform(Platform::Windows),
        PlatformComposition {
            platform: Platform::Windows,
            window_system: WindowSystemRuntime::Placeholder,
            process: ProcessRuntime::Placeholder,
            control: ControlRuntime::Placeholder,
            tray: TrayRuntime::Placeholder,
            diagnostics: DiagnosticsRuntime::Placeholder,
            autostart: AutostartRuntime::Placeholder,
        }
    );
}

#[test]
fn linux_and_windows_start_only_their_selected_components() {
    let mut linux_started = Vec::new();
    let linux = start(Platform::Linux, |component| {
        linux_started.push(component);
        ProviderStart::Placeholder
    })
    .expect("Linux placeholder providers start");

    assert_eq!(linux.composition, choose_platform(Platform::Linux));
    assert_eq!(linux_started, linux.composition.components());

    let mut windows_started = Vec::new();
    let windows = start(Platform::Windows, |component| {
        windows_started.push(component);
        ProviderStart::Placeholder
    })
    .expect("Windows placeholder providers start");

    assert_eq!(windows.composition, choose_platform(Platform::Windows));
    assert_eq!(windows_started, windows.composition.components());
    assert!(
        windows_started
            .iter()
            .all(|component| component.is_placeholder())
    );
}

#[test]
fn windows_placeholder_reports_the_bounded_runtime_capability() {
    assert_eq!(
        startup_capability(Platform::Linux),
        StartupCapability::ResidentDaemon
    );
    assert_eq!(
        startup_capability(Platform::Windows),
        StartupCapability::PlaceholderOnly
    );
}
