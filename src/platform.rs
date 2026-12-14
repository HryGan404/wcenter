//! Explicit selection of one Platform runtime composition.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    Linux,
    Windows,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowSystemRuntime {
    X11,
    Placeholder,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessRuntime {
    Unix,
    Placeholder,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlRuntime {
    SessionDbus,
    Placeholder,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrayRuntime {
    StatusNotifier,
    Placeholder,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticsRuntime {
    UnixFile,
    Placeholder,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutostartRuntime {
    Xdg,
    Placeholder,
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

pub const fn composition_for(platform: Platform) -> PlatformComposition {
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
            window_system: WindowSystemRuntime::Placeholder,
            process: ProcessRuntime::Placeholder,
            control: ControlRuntime::Placeholder,
            tray: TrayRuntime::Placeholder,
            diagnostics: DiagnosticsRuntime::Placeholder,
            autostart: AutostartRuntime::Placeholder,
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
    composition_for(native_platform())
}
