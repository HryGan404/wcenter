use wcenter::platform::{
    AutostartRuntime, ControlRuntime, DiagnosticsRuntime, Platform, PlatformComposition,
    ProcessRuntime, TrayRuntime, WindowSystemRuntime, choose_platform,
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
fn windows_composition_selects_native_adapters() {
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
