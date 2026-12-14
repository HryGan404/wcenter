//! Windows resident composition for the first usable Trigger path.

use crate::application::{ApplicationService, Request, RunState};
#[cfg(target_os = "windows")]
use crate::effects::diagnostics::Diagnostics;

pub const CONTROL_MESSAGE: u32 = 0x8001;
const CONTROL_PAUSE: usize = 1;
const CONTROL_RESUME: usize = 2;
const CONTROL_QUIT: usize = 3;

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("{0}")]
    Startup(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeEvent {
    Hotkey,
    Control(Request),
}

/// Runs runtime events on the thread that owns the ApplicationService.
///
/// The caller returns `false` to end the message loop. Runtime control events
/// never maintain a second Active/Paused state or touch hotkey registration.
pub struct MessageLoop<W> {
    service: ApplicationService<W>,
}

impl<W> MessageLoop<W>
where
    W: crate::system::WindowSystem,
{
    pub fn new(service: ApplicationService<W>) -> Self {
        Self { service }
    }

    pub fn service(&self) -> &ApplicationService<W> {
        &self.service
    }

    pub fn dispatch(&mut self, event: RuntimeEvent) -> bool {
        match event {
            RuntimeEvent::Hotkey => {
                if self.service.state() == RunState::Active {
                    dispatch_trigger(&self.service);
                }
                true
            }
            RuntimeEvent::Control(request) => {
                let _ = self.service.request(request);
                !self.service.shutdown().requested()
            }
        }
    }
}

pub fn dispatch_trigger<W>(service: &ApplicationService<W>)
where
    W: crate::system::WindowSystem,
{
    let _ = service.request(Request::Trigger);
}

pub fn control_command(request: Request) -> Option<usize> {
    match request {
        Request::Pause => Some(CONTROL_PAUSE),
        Request::Resume => Some(CONTROL_RESUME),
        Request::Quit => Some(CONTROL_QUIT),
        Request::Status | Request::Autostart(_) | Request::Trigger => None,
    }
}

pub fn control_request(command: usize) -> Option<Request> {
    match command {
        CONTROL_PAUSE => Some(Request::Pause),
        CONTROL_RESUME => Some(Request::Resume),
        CONTROL_QUIT => Some(Request::Quit),
        _ => None,
    }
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
    let mut hotkey = match unsafe { register(message_window.handle()) } {
        Ok(hotkey) => hotkey,
        Err(error) => {
            diagnostics.trigger_registration_failed(&error.to_string());
            return Err(RuntimeError::Startup(error.to_string()));
        }
    };
    let service = ApplicationService::with_effects(
        WindowsWindowSystem::new(native),
        WindowsAutostart::<CurrentUserRun>::from_environment(),
        diagnostics.clone(),
        Arc::default(),
    );
    service.started();
    let mut message_loop = MessageLoop::new(service);
    let result = message_window.run(|event| message_loop.dispatch(event));
    hotkey.release();
    message_loop.service().stopped();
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::application::{Rect, Request, RunState};
    use crate::effects::autostart::{Autostart, AutostartError};
    use crate::effects::diagnostics::Diagnostics;
    use crate::system::{
        CurrentWindow, Eligibility, MoveTarget, NativeWindowFacts, SystemError, WindowSystem,
        WorkAreaSnapshot,
    };
    use crate::windows::window::{
        NativeError, NativeForegroundWindow, NativeWindowHandle, NativeWindowPosition,
        NativeWorkArea, WindowsNative, WindowsWindowSystem,
    };

    use super::{MessageLoop, RuntimeEvent, dispatch_trigger};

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

    #[derive(Clone, Default)]
    struct CapturedDiagnostics {
        messages: Arc<Mutex<Vec<String>>>,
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

        fn window_rect(&self, _window: NativeWindowHandle) -> Result<Rect, NativeError> {
            unreachable!()
        }

        fn work_areas(&self) -> Result<Vec<NativeWorkArea>, NativeError> {
            unreachable!()
        }

        fn place_window(
            &self,
            _window: NativeWindowHandle,
            _target: NativeWindowPosition,
        ) -> Result<(), NativeError> {
            unreachable!()
        }
    }

    struct CountingNative {
        foreground_calls: Arc<AtomicUsize>,
        window_requests: Arc<Mutex<Vec<WindowRequest>>>,
    }

    impl CountingNative {
        fn new(foreground_calls: Arc<AtomicUsize>) -> Self {
            Self {
                foreground_calls,
                window_requests: Arc::default(),
            }
        }

        fn with_requests(
            foreground_calls: Arc<AtomicUsize>,
            window_requests: Arc<Mutex<Vec<WindowRequest>>>,
        ) -> Self {
            Self {
                foreground_calls,
                window_requests,
            }
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum WindowRequest {
        Foreground,
        FrameBounds,
        WindowRect,
        WorkAreas,
        Place,
    }

    impl WindowsNative for CountingNative {
        fn foreground_window(&self) -> Result<Option<NativeForegroundWindow>, NativeError> {
            self.foreground_calls.fetch_add(1, Ordering::SeqCst);
            self.window_requests
                .lock()
                .expect("window request mutex")
                .push(WindowRequest::Foreground);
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
            self.window_requests
                .lock()
                .expect("window request mutex")
                .push(WindowRequest::FrameBounds);
            Ok(Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            })
        }

        fn window_rect(&self, _window: NativeWindowHandle) -> Result<Rect, NativeError> {
            self.window_requests
                .lock()
                .expect("window request mutex")
                .push(WindowRequest::WindowRect);
            Ok(Rect {
                x: -8,
                y: -31,
                width: 116,
                height: 139,
            })
        }

        fn work_areas(&self) -> Result<Vec<NativeWorkArea>, NativeError> {
            self.window_requests
                .lock()
                .expect("window request mutex")
                .push(WindowRequest::WorkAreas);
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
            _target: NativeWindowPosition,
        ) -> Result<(), NativeError> {
            self.window_requests
                .lock()
                .expect("window request mutex")
                .push(WindowRequest::Place);
            Ok(())
        }
    }

    #[test]
    fn pause_and_resume_control_the_same_service_without_releasing_the_hotkey() {
        let foreground_calls = Arc::new(AtomicUsize::new(0));
        let native = CountingNative::new(Arc::clone(&foreground_calls));
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(native),
            DisabledAutostart,
        );
        let registration = crate::windows::hotkey::HotkeyRegistration::synthetic(true);
        let mut message_loop = MessageLoop::new(service);

        assert_eq!(message_loop.service().state(), RunState::Active);
        assert!(registration.is_registered());
        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Pause)));
        assert_eq!(message_loop.service().state(), RunState::Paused);
        assert!(registration.is_registered());

        assert!(message_loop.dispatch(RuntimeEvent::Hotkey));
        assert_eq!(foreground_calls.load(Ordering::SeqCst), 0);
        assert!(registration.is_registered());

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Resume)));
        assert_eq!(message_loop.service().state(), RunState::Active);
        assert!(registration.is_registered());

        assert!(message_loop.dispatch(RuntimeEvent::Hotkey));
        assert_eq!(foreground_calls.load(Ordering::SeqCst), 1);
        assert!(registration.is_registered());
    }

    #[test]
    fn a_control_message_reaches_the_service_only_through_the_shared_message_loop() {
        let foreground_calls = Arc::new(AtomicUsize::new(0));
        let window_requests = Arc::new(Mutex::new(Vec::new()));
        let native = CountingNative::with_requests(
            Arc::clone(&foreground_calls),
            Arc::clone(&window_requests),
        );
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(native),
            DisabledAutostart,
        );
        let mut message_loop = MessageLoop::new(service);
        let registration = crate::windows::hotkey::HotkeyRegistration::synthetic(true);

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Pause)));
        assert!(
            window_requests
                .lock()
                .expect("window request mutex")
                .is_empty()
        );
        assert!(registration.is_registered());

        assert!(message_loop.dispatch(RuntimeEvent::Hotkey));
        assert_eq!(*window_requests.lock().expect("window request mutex"), []);
        assert!(registration.is_registered());

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Resume)));
        assert!(message_loop.dispatch(RuntimeEvent::Hotkey));
        assert_eq!(
            *window_requests.lock().expect("window request mutex"),
            [
                WindowRequest::Foreground,
                WindowRequest::FrameBounds,
                WindowRequest::WindowRect,
                WindowRequest::WorkAreas,
                WindowRequest::Place
            ]
        );
        assert!(registration.is_registered());
    }

    #[test]
    fn one_trigger_error_is_logged_without_ending_the_message_loop() {
        let diagnostics = CapturedDiagnostics::default();
        let service = crate::application::ApplicationService::with_diagnostics(
            WindowsWindowSystem::new(FailingNative),
            DisabledAutostart,
            diagnostics.clone(),
        );
        let mut message_loop = MessageLoop::new(service);

        assert!(message_loop.dispatch(RuntimeEvent::Hotkey));
        assert_eq!(message_loop.service().state(), RunState::Active);
        assert_eq!(diagnostics.messages().len(), 1);
        assert!(message_loop.dispatch(RuntimeEvent::Hotkey));
        assert_eq!(message_loop.service().state(), RunState::Active);
        assert_eq!(diagnostics.messages().len(), 2);
    }

    #[test]
    fn quit_command_stops_the_message_loop_after_the_service_accepts_it() {
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let mut message_loop = MessageLoop::new(service);

        assert!(!message_loop.dispatch(RuntimeEvent::Control(Request::Quit)));
        assert!(message_loop.service().shutdown().requested());
    }

    #[test]
    fn repeated_quit_is_idempotent_and_keeps_the_message_loop_ended() {
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let mut message_loop = MessageLoop::new(service);

        assert!(!message_loop.dispatch(RuntimeEvent::Control(Request::Quit)));
        assert!(!message_loop.dispatch(RuntimeEvent::Control(Request::Quit)));
        assert!(message_loop.service().shutdown().requested());
    }

    #[test]
    fn one_hotkey_event_dispatches_one_trigger_and_an_error_keeps_the_path_alive() {
        let diagnostics = CapturedDiagnostics::default();
        let service = crate::application::ApplicationService::with_diagnostics(
            WindowsWindowSystem::new(FailingNative),
            DisabledAutostart,
            diagnostics.clone(),
        );
        dispatch_trigger(&service);
        assert_eq!(service.state(), crate::application::RunState::Active);
        assert_eq!(diagnostics.messages().len(), 1);
        assert_eq!(
            diagnostics.messages()[0],
            "window system operation failed: foreground lookup failed"
        );
    }

    #[test]
    fn default_application_state_is_active_after_startup() {
        let native = RuntimeNative;
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(native),
            DisabledAutostart,
        );
        let message_loop = MessageLoop::new(service);
        assert_eq!(message_loop.service().state(), RunState::Active);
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

        fn window_rect(&self, _window: NativeWindowHandle) -> Result<Rect, NativeError> {
            Ok(Rect {
                x: -8,
                y: -31,
                width: 116,
                height: 139,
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
            _target: NativeWindowPosition,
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
        dispatch_trigger(&service);
    }
}
