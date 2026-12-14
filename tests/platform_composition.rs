use wcenter::platform::{
    AutostartRuntime, ControlRuntime, DiagnosticsRuntime, Platform, PlatformComposition,
    ProcessRuntime, TrayRuntime, WindowSystemRuntime, composition_for,
};

#[test]
fn linux_composition_selects_the_x11_and_session_dbus_runtime() {
    assert_eq!(
        composition_for(Platform::Linux),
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
        composition_for(Platform::Windows),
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
