use wcenter::platform::{
    AutostartRuntime, ComponentKind, ControlRuntime, DiagnosticsRuntime, Platform,
    PlatformComposition, ProcessRuntime, ProviderStart, StartupCapability, TrayRuntime,
    WindowSystemRuntime, choose_platform, start, startup_capability,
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
fn windows_state_adapters_replace_only_the_implemented_placeholders() {
    assert_eq!(
        choose_platform(Platform::Windows),
        PlatformComposition {
            platform: Platform::Windows,
            window_system: WindowSystemRuntime::Win32,
            process: ProcessRuntime::NamedMutex,
            control: ControlRuntime::NamedPipes,
            tray: TrayRuntime::NativeNotificationArea,
            diagnostics: DiagnosticsRuntime::WindowsFile,
            autostart: AutostartRuntime::WindowsRegistry,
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
    assert_eq!(
        windows_started
            .iter()
            .filter(|component| !component.is_placeholder())
            .map(|component| component.kind)
            .collect::<Vec<_>>(),
        [
            ComponentKind::WindowSystem,
            ComponentKind::Process,
            ComponentKind::Control,
            ComponentKind::Tray,
            ComponentKind::Diagnostics,
            ComponentKind::Autostart,
        ]
    );
}

#[test]
fn windows_composition_reports_the_resident_runtime_capability() {
    assert_eq!(
        startup_capability(Platform::Linux),
        StartupCapability::ResidentDaemon
    );
    assert_eq!(
        startup_capability(Platform::Windows),
        StartupCapability::ResidentDaemon
    );
}

#[test]
fn windows_tray_is_native_while_linux_tray_remains_status_notifier() {
    assert_eq!(
        choose_platform(Platform::Windows).tray,
        TrayRuntime::NativeNotificationArea
    );
    assert_eq!(
        choose_platform(Platform::Linux).tray,
        TrayRuntime::StatusNotifier
    );
}
