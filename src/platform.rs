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
    Placeholder,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessRuntime {
    Unix,
    Placeholder,
    NamedMutex,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlRuntime {
    SessionDbus,
    Placeholder,
    NamedPipes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrayRuntime {
    StatusNotifier,
    NativeNotificationArea,
    Placeholder,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticsRuntime {
    UnixFile,
    Placeholder,
    WindowsFile,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutostartRuntime {
    Xdg,
    Placeholder,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComponentKind {
    WindowSystem,
    Process,
    Control,
    Tray,
    Diagnostics,
    Autostart,
}

impl PlatformComposition {
    pub const fn components(self) -> [RuntimeComponent; 6] {
        [
            RuntimeComponent {
                kind: ComponentKind::WindowSystem,
                placeholder: matches!(self.window_system, WindowSystemRuntime::Placeholder),
            },
            RuntimeComponent {
                kind: ComponentKind::Process,
                placeholder: matches!(self.process, ProcessRuntime::Placeholder),
            },
            RuntimeComponent {
                kind: ComponentKind::Control,
                placeholder: matches!(self.control, ControlRuntime::Placeholder),
            },
            RuntimeComponent {
                kind: ComponentKind::Tray,
                placeholder: matches!(self.tray, TrayRuntime::Placeholder),
            },
            RuntimeComponent {
                kind: ComponentKind::Diagnostics,
                placeholder: matches!(self.diagnostics, DiagnosticsRuntime::Placeholder),
            },
            RuntimeComponent {
                kind: ComponentKind::Autostart,
                placeholder: matches!(self.autostart, AutostartRuntime::Placeholder),
            },
        ]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeComponent {
    pub kind: ComponentKind,
    placeholder: bool,
}

impl RuntimeComponent {
    pub const fn is_placeholder(self) -> bool {
        self.placeholder
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderStart {
    Placeholder,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartupCapability {
    ResidentDaemon,
    PlaceholderOnly,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StartedPlatform {
    pub composition: PlatformComposition,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlatformStartError;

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

pub const fn startup_capability(platform: Platform) -> StartupCapability {
    match platform {
        Platform::Linux => StartupCapability::ResidentDaemon,
        Platform::Windows => StartupCapability::ResidentDaemon,
    }
}

pub fn start<F>(
    platform: Platform,
    mut start_provider: F,
) -> Result<StartedPlatform, PlatformStartError>
where
    F: FnMut(RuntimeComponent) -> ProviderStart,
{
    let composition = choose_platform(platform);
    for component in composition.components() {
        match start_provider(component) {
            ProviderStart::Placeholder => {}
        }
    }
    Ok(StartedPlatform { composition })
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
        assert!(
            composition
                .components()
                .iter()
                .filter(|component| matches!(
                    component.kind,
                    ComponentKind::Diagnostics | ComponentKind::Autostart
                ))
                .all(|component| !component.is_placeholder())
        );
    }
}
