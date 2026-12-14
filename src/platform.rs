//! Explicit selection of one Platform runtime composition.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    Linux,
    Windows,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowSystemRuntime {
    X11,
    Win32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessRuntime {
    Unix,
    NamedMutex,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlRuntime {
    SessionDbus,
    NamedPipes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrayRuntime {
    StatusNotifier,
    NativeNotificationArea,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticsRuntime {
    UnixFile,
    WindowsFile,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutostartRuntime {
    Xdg,
    WindowsRegistry,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlatformComposition {
    pub platform: Platform,
    pub window_system: WindowSystemRuntime,
    pub process: ProcessRuntime,
    pub control: ControlRuntime,
    pub tray: TrayRuntime,
    pub diagnostics: DiagnosticsRuntime,
    pub autostart: AutostartRuntime,
}

pub const fn choose_platform(platform: Platform) -> PlatformComposition {
    match platform {
        Platform::Linux => PlatformComposition {
            platform,
            window_system: WindowSystemRuntime::X11,
            process: ProcessRuntime::Unix,
            control: ControlRuntime::SessionDbus,
            tray: TrayRuntime::StatusNotifier,
            diagnostics: DiagnosticsRuntime::UnixFile,
            autostart: AutostartRuntime::Xdg,
        },
        Platform::Windows => PlatformComposition {
            platform,
            window_system: WindowSystemRuntime::Win32,
            process: ProcessRuntime::NamedMutex,
            control: ControlRuntime::NamedPipes,
            tray: TrayRuntime::NativeNotificationArea,
            diagnostics: DiagnosticsRuntime::WindowsFile,
            autostart: AutostartRuntime::WindowsRegistry,
        },
    }
}

pub const fn native_platform() -> Platform {
    if cfg!(target_os = "windows") {
        Platform::Windows
    } else {
        Platform::Linux
    }
}

pub const fn native_composition() -> PlatformComposition {
    choose_platform(native_platform())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_composition_selects_windows_state_adapters() {
        let composition = choose_platform(Platform::Windows);
        assert_eq!(composition.window_system, WindowSystemRuntime::Win32);
        assert_eq!(composition.process, ProcessRuntime::NamedMutex);
        assert_eq!(composition.control, ControlRuntime::NamedPipes);
        assert_eq!(composition.diagnostics, DiagnosticsRuntime::WindowsFile);
        assert_eq!(composition.autostart, AutostartRuntime::WindowsRegistry);
        assert_eq!(
            composition,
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
}
