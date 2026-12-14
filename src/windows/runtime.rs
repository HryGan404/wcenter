//! Windows resident composition for the first usable Trigger path.

use crate::application::{ApplicationService, Request};
use crate::effects::diagnostics::Diagnostics;

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("{0}")]
    Startup(String),
}

pub fn dispatch_trigger<W, D>(service: &ApplicationService<W>, diagnostics: &D)
where
    W: crate::system::WindowSystem,
    D: Diagnostics + ?Sized,
{
    let _ = service.request(Request::Trigger).inspect_err(|error| {
        diagnostics.window_system_error(&format!("trigger processing failed: {error}"));
    });
}

#[cfg(target_os = "windows")]
pub fn run() -> Result<(), RuntimeError> {
    use std::sync::Arc;

    use crate::windows::autostart::{CurrentUserRun, WindowsAutostart};
    use crate::windows::diagnostics::WindowsDiagnostics;
    use crate::windows::hotkey::{MessageWindow, register};
    use crate::windows::window::{Win32Native, WindowsWindowSystem};

    let native = Win32Native::new().map_err(|error| RuntimeError::Startup(error.0))?;
    let diagnostics = Arc::new(WindowsDiagnostics::from_environment());
    let message_window = MessageWindow::create().map_err(|error| {
        RuntimeError::Startup(format!(
            "failed to initialize the Windows message loop: {error}"
        ))
    })?;
    // SAFETY: the message window and its HWND live on this thread for the loop.
    let mut hotkey = match unsafe { register(message_window.hwnd()) } {
        Ok(hotkey) => hotkey,
        Err(error) => {
            diagnostics.trigger_registration_failed(&error.to_string());
            return Err(RuntimeError::Startup(error.to_string()));
        }
    };
    let service = Arc::new(ApplicationService::with_effects(
        WindowsWindowSystem::new(native),
        WindowsAutostart::<CurrentUserRun>::from_environment(),
        diagnostics.clone(),
        Arc::default(),
    ));
    service.started();
    let result = message_window.run(|| dispatch_trigger(&service, diagnostics.as_ref()));
    hotkey.release();
    service.stopped();
    result.map_err(|error| RuntimeError::Startup(error.to_string()))
}

#[cfg(not(target_os = "windows"))]
pub fn run() -> Result<(), RuntimeError> {
    Err(RuntimeError::Startup(
        "Windows resident runtime is only available on Windows".into(),
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use crate::application::Rect;
    use crate::effects::autostart::{Autostart, AutostartError};
    use crate::effects::diagnostics::Diagnostics;
    use crate::system::{
        CurrentWindow, Eligibility, MoveTarget, NativeWindowFacts, SystemError, WindowSystem,
        WorkAreaSnapshot,
    };
    use crate::windows::window::{
        NativeError, NativeForegroundWindow, NativeWindowHandle, NativeWorkArea, WindowsNative,
        WindowsWindowSystem,
    };

    use super::dispatch_trigger;

    struct DisabledAutostart;

    impl Autostart for DisabledAutostart {
        fn status(&self) -> Result<bool, AutostartError> {
            Ok(false)
        }

        fn enable(&self) -> Result<(), AutostartError> {
            Ok(())
        }

        fn disable(&self) -> Result<(), AutostartError> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct CapturedDiagnostics {
        messages: Mutex<Vec<String>>,
    }

    impl CapturedDiagnostics {
        fn messages(&self) -> Vec<String> {
            self.messages.lock().expect("diagnostic mutex").clone()
        }
    }

    impl Diagnostics for CapturedDiagnostics {
        fn started(&self) {}
        fn stopped(&self) {}
        fn paused(&self) {}
        fn resumed(&self) {}
        fn trigger_registered(&self) {}
        fn trigger_registration_failed(&self, _error: &str) {}
        fn trigger_succeeded(&self, _outcome: crate::application::TriggerOutcome) {}
        fn trigger_skipped(&self, _window: Option<u32>, _reason: &str) {}
        fn window_system_error(&self, error: &str) {
            self.messages
                .lock()
                .expect("diagnostic mutex")
                .push(error.into());
        }
        fn control_error(&self, _error: &str) {}
        fn tray_error(&self, _error: &str) {}
        fn autostart_error(&self, _error: &str) {}
    }

    struct FailingNative;

    impl WindowsNative for FailingNative {
        fn foreground_window(&self) -> Result<Option<NativeForegroundWindow>, NativeError> {
            Err(NativeError("foreground lookup failed".into()))
        }

        fn extended_frame_bounds(&self, _window: NativeWindowHandle) -> Result<Rect, NativeError> {
            unreachable!()
        }

        fn work_areas(&self) -> Result<Vec<NativeWorkArea>, NativeError> {
            unreachable!()
        }

        fn place_window(
            &self,
            _window: NativeWindowHandle,
            _target: MoveTarget,
        ) -> Result<(), NativeError> {
            unreachable!()
        }
    }

    #[test]
    fn one_hotkey_event_dispatches_one_trigger_and_an_error_keeps_the_path_alive() {
        let diagnostics = CapturedDiagnostics::default();
        let service = crate::application::ApplicationService::with_diagnostics(
            WindowsWindowSystem::new(FailingNative),
            DisabledAutostart,
            CapturedDiagnostics::default(),
        );
        dispatch_trigger(&service, &diagnostics);
        assert_eq!(service.state(), crate::application::RunState::Active);
        assert_eq!(diagnostics.messages().len(), 1);
        assert!(diagnostics.messages()[0].contains(
            "trigger processing failed: window system operation failed: foreground lookup failed"
        ));
    }

    #[test]
    fn default_application_state_is_active_after_startup() {
        let native = RuntimeNative;
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(native),
            DisabledAutostart,
        );
        assert_eq!(service.state(), crate::application::RunState::Active);
    }

    struct RuntimeNative;

    impl WindowsNative for RuntimeNative {
        fn foreground_window(&self) -> Result<Option<NativeForegroundWindow>, NativeError> {
            Ok(Some(NativeForegroundWindow {
                handle: 7,
                identity: NativeWindowHandle(7),
                state: NativeWindowFacts {
                    current_process: false,
                    visible: true,
                    top_level: true,
                    minimized: false,
                    maximized: false,
                    owned: false,
                    tool_window: false,
                    no_activate: false,
                    dialog: false,
                },
            }))
        }

        fn extended_frame_bounds(&self, _window: NativeWindowHandle) -> Result<Rect, NativeError> {
            Ok(Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            })
        }

        fn work_areas(&self) -> Result<Vec<NativeWorkArea>, NativeError> {
            Ok(vec![NativeWorkArea {
                index: 0,
                rect: Rect {
                    x: 0,
                    y: 0,
                    width: 1_000,
                    height: 800,
                },
                primary: true,
            }])
        }

        fn place_window(
            &self,
            _window: NativeWindowHandle,
            _target: MoveTarget,
        ) -> Result<(), NativeError> {
            Ok(())
        }
    }

    #[test]
    fn fake_native_snapshot_is_available_to_the_resident_seam() {
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(RuntimeNative),
            DisabledAutostart,
        );
        let snapshot = service
            .window_system()
            .snapshot_current_window()
            .expect("snapshot succeeds")
            .expect("foreground exists");
        assert_eq!(snapshot.window, 7);
        assert_eq!(snapshot.eligibility, Eligibility::Eligible);
    }

    #[test]
    fn partial_execution_has_no_platform_generic_diagnostics_requirement() {
        struct Minimal;
        impl WindowSystem for Minimal {
            fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError> {
                Ok(None)
            }

            fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError> {
                unreachable!()
            }

            fn move_window_keep_size(
                &self,
                _window: u32,
                _target: MoveTarget,
            ) -> Result<(), SystemError> {
                unreachable!()
            }
        }
        let service = crate::application::ApplicationService::new(Minimal, DisabledAutostart);
        dispatch_trigger(&service, &CapturedDiagnostics::default());
    }
}
