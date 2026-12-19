//! Windows resident composition for the first usable Trigger path.

use crate::application::{ApplicationService, Request, Response, ServiceError};
#[cfg(target_os = "windows")]
use crate::effects::diagnostics::Diagnostics;
use std::sync::mpsc;

pub const CONTROL_MESSAGE: u32 = 0x8001;
const CONTROL_PAUSE: usize = 1;
const CONTROL_RESUME: usize = 2;
const CONTROL_QUIT: usize = 3;

#[cfg(target_os = "windows")]
pub(crate) fn control_only_suffix() -> Option<String> {
    // Integration binaries must never race the production mutex or pipe.
    #[cfg(all(feature = "windows-test-runtime", debug_assertions))]
    if let Ok(instance) = std::env::var("WCENTER_WINDOWS_CONTROL_STATE") {
        return Some(format!("integration-{instance}"));
    }
    None
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("{0}")]
    Startup(String),
}

#[derive(Debug)]
pub enum RuntimeEvent {
    Trigger,
    Control(Request),
    TrayTaskbarCreated,
    ControlBytes {
        bytes: Vec<u8>,
        reply: mpsc::SyncSender<crate::platforms::windows::control::DispatchOutcome>,
    },
    IpcWriteComplete,
}

/// Runs runtime events on the thread that owns the ApplicationService.
///
/// The caller returns `false` to end the message loop. Runtime control events
/// never maintain a second Active/Paused state or touch Trigger registration.
pub struct MessageLoop<W> {
    service: ApplicationService<W>,
    accepted_quit: bool,
    message_loop_stopped: bool,
    #[cfg(target_os = "windows")]
    message_window: Option<crate::platforms::windows::hotkey::MessageWindowHandle>,
    tray_state: Option<crate::platforms::windows::tray::MenuModel>,
}

pub trait RuntimeDriver {
    fn dispatch(&mut self, event: RuntimeEvent) -> bool;
    fn report_tray_error(&self, error: &str);
    fn tray_request(
        &self,
        action: crate::platforms::windows::tray::MenuAction,
    ) -> Result<Request, crate::platforms::windows::tray::TrayServiceError>;
    fn update_tray_menu(&mut self, tray: &mut dyn TraySurface) -> std::io::Result<()>;
}

impl<W> MessageLoop<W>
where
    W: crate::system::WindowSystem,
{
    pub fn new(service: ApplicationService<W>) -> Self {
        Self {
            service,
            accepted_quit: false,
            message_loop_stopped: false,
            #[cfg(target_os = "windows")]
            message_window: None,
            tray_state: None,
        }
    }

    #[cfg(target_os = "windows")]
    pub fn with_message_window(
        service: ApplicationService<W>,
        message_window: crate::platforms::windows::hotkey::MessageWindowHandle,
    ) -> Self {
        // This construction seam also exercises status/pause/resume through the
        // same message window before a real Quit can close it.
        Self {
            service,
            accepted_quit: false,
            message_loop_stopped: false,
            message_window: Some(message_window),
            tray_state: None,
        }
    }

    pub fn with_tray_state(
        mut self,
        tray_state: crate::platforms::windows::tray::MenuModel,
    ) -> Self {
        self.tray_state = Some(tray_state);
        self
    }

    pub fn tray_state(&self) -> Option<&crate::platforms::windows::tray::MenuModel> {
        self.tray_state.as_ref()
    }

    pub fn sync_tray(&mut self, tray: &mut dyn TraySurface) -> std::io::Result<()> {
        let Some(model) = &mut self.tray_state else {
            return Ok(());
        };
        if tray.render(model).is_err() {
            Self::refresh_tray_state(&self.service, model);
            tray.render(model)?;
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    pub fn mark_message_loop_stopped(&mut self) {
        self.message_loop_stopped = true;
    }

    pub fn service(&self) -> &ApplicationService<W> {
        &self.service
    }

    pub fn dispatch(&mut self, event: RuntimeEvent) -> bool {
        match event {
            RuntimeEvent::Trigger => {
                if self.accepted_quit {
                    return true;
                }
                if self.service.shutdown().requested() {
                    return true;
                }
                dispatch_trigger(&self.service);
                true
            }
            RuntimeEvent::Control(request) => {
                let quit_accepted = matches!(request, Request::Quit);
                let service_result = self.service.request(request);
                if let Err(error) = &service_result {
                    self.service.diagnostics().control_error(&error.to_string());
                }
                Self::update_snapshot(
                    &self.service,
                    &mut self.tray_state,
                    request,
                    &service_result,
                );
                self.accepted_quit |=
                    quit_accepted && service_result.is_ok() && self.service.shutdown().requested();
                #[cfg(target_os = "windows")]
                if self.accepted_quit {
                    if let Some(message_window) = &self.message_window {
                        if let Err(error) = message_window.post_ipc_write_complete() {
                            self.service.diagnostics().control_error(&format!(
                                "failed to complete direct Windows Quit: {error}"
                            ));
                            return message_window.stop_loop().is_ok();
                        }
                    }
                }
                true
            }
            RuntimeEvent::TrayTaskbarCreated => true,
            RuntimeEvent::ControlBytes { bytes, reply } => {
                let outcome = crate::platforms::windows::control::dispatch_bytes_with(
                    &self.service,
                    &bytes,
                    |request, result| {
                        Self::update_snapshot(&self.service, &mut self.tray_state, request, result);
                    },
                );
                self.accepted_quit |= outcome.quit_accepted;
                // The IPC worker may have timed out while this event was queued.
                // In that case nobody can post IpcWriteComplete for this Quit.
                let quit = outcome.quit_accepted;
                if reply.send(outcome).is_err() && quit {
                    return !self.complete_accepted_quit();
                }
                // Keep the message window alive until the response is written
                // and the completion event, when applicable, is processed.
                true
            }
            RuntimeEvent::IpcWriteComplete => !self.complete_accepted_quit(),
        }
    }

    fn update_snapshot(
        service: &ApplicationService<W>,
        snapshot: &mut Option<crate::platforms::windows::tray::MenuModel>,
        request: Request,
        result: &Result<Response, ServiceError>,
    ) {
        use crate::application::AutostartRequest;
        use crate::platforms::windows::tray::{MenuAction, MenuModel};
        let Some(menu) = snapshot else { return };
        match result {
            Ok(Response::Paused | Response::Resumed) => {
                let state = service.state();
                if state != menu.state {
                    let checked = menu
                        .items
                        .iter()
                        .any(|item| item.action == MenuAction::ToggleAutostart && item.checked);
                    *menu = MenuModel::new(state, checked);
                }
            }
            Ok(Response::Status { autostart, .. } | Response::Autostart(autostart)) => {
                *menu = MenuModel::new(service.state(), *autostart);
            }
            Err(_)
                if matches!(
                    request,
                    Request::Autostart(AutostartRequest::On | AutostartRequest::Off)
                ) =>
            {
                // A write can succeed even if reading its result failed.
                Self::refresh_tray_state(service, menu);
            }
            Err(error) if matches!(request, Request::Status | Request::Autostart(_)) => {
                service
                    .diagnostics()
                    .tray_error(&format!("failed to refresh tray state: {error}"));
            }
            _ => {}
        }
    }

    fn refresh_tray_state(
        service: &ApplicationService<W>,
        menu: &mut crate::platforms::windows::tray::MenuModel,
    ) {
        match crate::platforms::windows::tray::MenuModel::from_service(service) {
            Ok(model) => *menu = model,
            Err(error) => service.diagnostics().tray_error(&format!(
                "failed to refresh tray state; keeping the last Autostart value: {error}"
            )),
        }
    }

    pub fn accepted_quit(&self) -> bool {
        self.accepted_quit
    }

    pub fn complete_accepted_quit(&mut self) -> bool {
        if !self.accepted_quit || self.message_loop_stopped {
            return false;
        }
        self.message_loop_stopped = true;
        true
    }

    pub fn message_loop_stopped(&self) -> bool {
        self.message_loop_stopped
    }
}

#[cfg(any(target_os = "windows", test))]
pub fn dispatch_taskbar_created_with<T, R>(tray: &mut T, runtime: &mut R) -> bool
where
    T: crate::platforms::windows::tray::ShellEffect + TraySurface,
    R: RuntimeDriver + ?Sized,
{
    let icon_recreated = tray.update_icon_after_taskbar_created().is_ok();
    if !icon_recreated {
        runtime.report_tray_error(
            "failed to recreate the notification-area icon after TaskbarCreated; continuing without tray",
        );
    }
    let keep_running = runtime.dispatch(RuntimeEvent::TrayTaskbarCreated);
    if icon_recreated {
        if let Err(error) = runtime.update_tray_menu(tray) {
            runtime.report_tray_error(&format!(
                "failed to refresh the tray menu after TaskbarCreated: {error}"
            ));
        }
    }
    keep_running
}

pub trait TraySurface {
    fn render(&mut self, model: &crate::platforms::windows::tray::MenuModel)
    -> std::io::Result<()>;
}

impl<F> TraySurface for F
where
    F: FnMut(&crate::platforms::windows::tray::MenuModel) -> std::io::Result<()>,
{
    fn render(
        &mut self,
        model: &crate::platforms::windows::tray::MenuModel,
    ) -> std::io::Result<()> {
        self(model)
    }
}

impl<W> RuntimeDriver for MessageLoop<W>
where
    W: crate::system::WindowSystem,
{
    fn dispatch(&mut self, event: RuntimeEvent) -> bool {
        MessageLoop::dispatch(self, event)
    }

    fn report_tray_error(&self, error: &str) {
        self.service.diagnostics().tray_error(error);
    }

    fn tray_request(
        &self,
        action: crate::platforms::windows::tray::MenuAction,
    ) -> Result<Request, crate::platforms::windows::tray::TrayServiceError> {
        crate::platforms::windows::tray::request_from_service(&self.service, action)
    }

    fn update_tray_menu(&mut self, tray: &mut dyn TraySurface) -> std::io::Result<()> {
        MessageLoop::sync_tray(self, tray)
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

pub trait CleanupStep {
    fn run(&mut self) -> std::io::Result<()>;
}

pub fn cleanup_quit_sequence<H, C, S, F>(
    hotkey: &mut H,
    control: &mut C,
    singleton: &mut S,
    mut on_error: F,
) -> Vec<&'static str>
where
    H: CleanupStep,
    C: CleanupStep,
    S: CleanupStep,
    F: FnMut(&str, &std::io::Error),
{
    let mut attempted = Vec::new();
    for (name, step) in [
        ("release hotkey", hotkey as &mut dyn CleanupStep),
        ("stop IPC", control as &mut dyn CleanupStep),
        ("release singleton", singleton as &mut dyn CleanupStep),
    ] {
        attempted.push(name);
        if let Err(error) = step.run() {
            on_error(name, &error);
        }
    }
    attempted
}

#[cfg(target_os = "windows")]
pub fn run() -> Result<(), RuntimeError> {
    use std::sync::Arc;

    use crate::platforms::windows::autostart::{CurrentUserRun, WindowsAutostart};
    use crate::platforms::windows::control::{
        IpcThread, NativeSingleton, PRODUCTION_INSTANCE_SUFFIX, StartError, StartOutcome,
        native_instance_names_with_suffix, start_with_instance,
    };
    use crate::platforms::windows::diagnostics::WindowsDiagnostics;
    use crate::platforms::windows::hotkey::{MessageWindow, register};
    use crate::platforms::windows::window::{RuntimeNative, WindowsWindowSystem};

    let suffix = control_only_suffix();
    let control_only = suffix.is_some();
    let diagnostics: Arc<dyn Diagnostics + Send + Sync> = if control_only {
        Arc::new(crate::effects::diagnostics::NoopDiagnostics)
    } else {
        Arc::new(WindowsDiagnostics::from_environment())
    };
    let suffix = suffix.as_deref().unwrap_or(PRODUCTION_INSTANCE_SUFFIX);
    let names = native_instance_names_with_suffix(Some(suffix)).map_err(|error| {
        diagnostics.control_error(&error.to_string());
        RuntimeError::Startup(format!(
            "failed to identify the current Windows user session: {error}"
        ))
    })?;
    let (mut singleton, message_window) =
        match start_with_instance(&NativeSingleton, &names, || {
            let message_window =
                MessageWindow::create_with_suffix(suffix).map_err(|error| error.to_string())?;
            Ok(message_window)
        }) {
            Ok(StartOutcome::AlreadyRunning) => {
                println!("wcenter is already running");
                return Ok(());
            }
            Ok(StartOutcome::Started {
                instance,
                resident: message_window,
            }) => (instance, message_window),
            Err(StartError::Singleton(error)) => {
                diagnostics.control_error(&error.to_string());
                return Err(RuntimeError::Startup(format!(
                    "failed to acquire the current user session mutex: {error}"
                )));
            }
            Err(StartError::Resident { instance, error }) => {
                drop(instance);
                return Err(RuntimeError::Startup(error));
            }
        };
    // SAFETY: the message window and its HWND live on this thread for the loop.
    let mut hotkey = if control_only {
        None
    } else {
        Some(match unsafe { register(message_window.handle()) } {
            Ok(hotkey) => hotkey,
            Err(error) => {
                diagnostics.trigger_registration_failed(&error.to_string());
                drop(message_window);
                drop(singleton);
                return Err(RuntimeError::Startup(error.to_string()));
            }
        })
    };
    let native =
        RuntimeNative::new(control_only).map_err(|error| RuntimeError::Startup(error.0))?;
    let autostart: Arc<dyn crate::effects::autostart::Autostart + Send + Sync> =
        Arc::new(WindowsAutostart::<CurrentUserRun>::from_environment());
    #[cfg(all(feature = "windows-test-runtime", debug_assertions))]
    let autostart = if control_only {
        Arc::new(crate::platforms::windows::test_support::DisabledAutostart)
            as Arc<dyn crate::effects::autostart::Autostart + Send + Sync>
    } else {
        autostart
    };
    let service = ApplicationService::with_effects(
        WindowsWindowSystem::new(native),
        autostart,
        diagnostics.clone(),
        Arc::default(),
    );
    let ipc = match IpcThread::start(
        names.pipe.clone(),
        message_window.handle(),
        diagnostics.clone(),
    ) {
        Ok(ipc) => ipc,
        Err(error) => {
            if let Some(hotkey) = &mut hotkey {
                hotkey.release();
            }
            diagnostics.control_error(&format!(
                "failed to initialize the Windows control channel: {error}"
            ));
            drop(message_window);
            drop(singleton);
            return Err(RuntimeError::Startup(format!(
                "failed to initialize the Windows control channel: {error}"
            )));
        }
    };
    service.started();
    let initial_tray_state =
        match crate::platforms::windows::tray::MenuModel::from_service(&service) {
            Ok(model) => Some(model),
            Err(error) => {
                diagnostics.tray_error(&format!(
                    "failed to read the initial tray state; continuing without tray: {error}"
                ));
                None
            }
        };
    let mut tray = if control_only {
        None
    } else {
        crate::platforms::windows::tray::initialize(
            suffix,
            initial_tray_state.as_ref(),
            diagnostics.as_ref(),
        )
    };
    if let (Some((tray, _)), Some(initial_tray_state)) =
        (tray.as_mut(), initial_tray_state.as_ref())
    {
        let _ = tray.sync(initial_tray_state);
    }
    let mut message_loop = MessageLoop::with_message_window(service, message_window.handle());
    if let Some(initial_tray_state) = initial_tray_state {
        message_loop = message_loop.with_tray_state(initial_tray_state);
    }
    let result = message_window.run(
        tray.as_mut().map(|(tray, message)| (tray, *message)),
        &mut message_loop,
    );
    message_loop.mark_message_loop_stopped();
    let runtime_exit = message_window.handle().take_runtime_exit();
    let mut ipc = std::sync::Mutex::new(ipc);
    if let Some(hotkey) = &mut hotkey {
        cleanup_quit_sequence(hotkey, &mut ipc, &mut singleton, |step, error| {
            diagnostics.control_error(&format!("cleanup step {step} failed: {error}"));
        });
    } else {
        let mut no_hotkey = NoopCleanup;
        cleanup_quit_sequence(&mut no_hotkey, &mut ipc, &mut singleton, |step, error| {
            diagnostics.control_error(&format!("cleanup step {step} failed: {error}"));
        });
    }
    message_loop.service().stopped();
    drop(message_window);
    drop(singleton);
    if let Some(reason) = runtime_exit {
        diagnostics.control_error(&format!(
            "Windows runtime exited after accepted Quit: {reason}"
        ));
    }
    result.map_err(|error| RuntimeError::Startup(error.to_string()))
}

#[cfg(target_os = "windows")]
struct NoopCleanup;

#[cfg(target_os = "windows")]
impl CleanupStep for NoopCleanup {
    fn run(&mut self) -> std::io::Result<()> {
        Ok(())
    }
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
    use crate::platforms::windows::window::{
        NativeError, NativeForegroundWindow, NativeWindowHandle, NativeWindowPosition,
        NativeWorkArea, WindowsNative, WindowsWindowSystem,
    };
    use crate::system::{
        CurrentWindow, Eligibility, MoveTarget, NativeWindowFacts, SystemError, WindowSystem,
        WorkAreaSnapshot,
    };

    #[cfg(target_os = "windows")]
    use super::RuntimeDriver;
    use super::{MessageLoop, RuntimeEvent, dispatch_trigger};

    use crate::platforms::windows::test_support::DisabledAutostart;

    #[derive(Default)]
    struct StatefulAutostart(Mutex<bool>);

    impl Autostart for StatefulAutostart {
        fn status(&self) -> Result<bool, AutostartError> {
            Ok(*self.0.lock().expect("autostart mutex"))
        }

        fn enable(&self) -> Result<(), AutostartError> {
            *self.0.lock().expect("autostart mutex") = true;
            Ok(())
        }

        fn disable(&self) -> Result<(), AutostartError> {
            *self.0.lock().expect("autostart mutex") = false;
            Ok(())
        }
    }

    struct FailingAutostart;

    impl Autostart for FailingAutostart {
        fn status(&self) -> Result<bool, AutostartError> {
            Err(AutostartError::UnmanagedValue("test".into()))
        }

        fn enable(&self) -> Result<(), AutostartError> {
            Err(AutostartError::UnmanagedValue("test".into()))
        }

        fn disable(&self) -> Result<(), AutostartError> {
            Err(AutostartError::UnmanagedValue("test".into()))
        }
    }

    #[derive(Default)]
    struct FlakyAutostart {
        reads: AtomicUsize,
        fail_status: std::sync::atomic::AtomicBool,
        enabled: std::sync::atomic::AtomicBool,
    }

    impl Autostart for FlakyAutostart {
        fn status(&self) -> Result<bool, AutostartError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            if self.fail_status.load(Ordering::SeqCst) {
                Err(AutostartError::Environment("status refresh failed".into()))
            } else {
                Ok(self.enabled.load(Ordering::SeqCst))
            }
        }

        fn enable(&self) -> Result<(), AutostartError> {
            self.enabled.store(true, Ordering::SeqCst);
            Ok(())
        }

        fn disable(&self) -> Result<(), AutostartError> {
            self.enabled.store(false, Ordering::SeqCst);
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

        fn tray_error_count(&self) -> usize {
            self.messages
                .lock()
                .expect("diagnostic mutex")
                .iter()
                .filter(|message| message.starts_with("tray error:"))
                .count()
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
        fn trigger_skipped(&self, _window: Option<usize>, reason: &str) {
            self.messages
                .lock()
                .unwrap()
                .push(format!("skip: {reason}"));
        }
        fn window_system_error(&self, error: &str) {
            self.messages
                .lock()
                .expect("diagnostic mutex")
                .push(error.into());
        }
        fn control_error(&self, error: &str) {
            self.messages
                .lock()
                .expect("diagnostic mutex")
                .push(error.into());
        }
        fn tray_error(&self, error: &str) {
            self.messages
                .lock()
                .expect("diagnostic mutex")
                .push(format!("tray error: {error}"));
        }
        fn autostart_error(&self, error: &str) {
            self.messages
                .lock()
                .unwrap()
                .push(format!("autostart: {error}"));
        }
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
        placed_positions: Arc<Mutex<Vec<NativeWindowPosition>>>,
    }

    impl CountingNative {
        fn new(foreground_calls: Arc<AtomicUsize>) -> Self {
            Self {
                foreground_calls,
                placed_positions: Arc::default(),
            }
        }
    }

    impl WindowsNative for CountingNative {
        fn foreground_window(&self) -> Result<Option<NativeForegroundWindow>, NativeError> {
            self.foreground_calls.fetch_add(1, Ordering::SeqCst);
            Ok(Some(NativeForegroundWindow {
                identity: NativeWindowHandle(7),
                state: NativeWindowFacts::APPLICATION,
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
                display_id: 0x1001,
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
            target: NativeWindowPosition,
        ) -> Result<(), NativeError> {
            self.placed_positions
                .lock()
                .expect("placement mutex")
                .push(target);
            Ok(())
        }
    }

    #[test]
    fn pause_and_resume_control_the_same_service_without_releasing_the_trigger() {
        let foreground_calls = Arc::new(AtomicUsize::new(0));
        let native = CountingNative::new(Arc::clone(&foreground_calls));
        let diagnostics = CapturedDiagnostics::default();
        let service = crate::application::ApplicationService::with_diagnostics(
            WindowsWindowSystem::new(native),
            DisabledAutostart,
            diagnostics.clone(),
        );
        let registration = crate::platforms::windows::hotkey::TriggerRegistration::synthetic(true);
        let mut message_loop = MessageLoop::new(service);

        assert_eq!(message_loop.service().state(), RunState::Active);
        assert!(registration.is_registered());
        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Pause)));
        assert_eq!(message_loop.service().state(), RunState::Paused);
        assert!(registration.is_registered());

        assert!(message_loop.dispatch(RuntimeEvent::Trigger));
        assert_eq!(foreground_calls.load(Ordering::SeqCst), 0);
        assert!(
            diagnostics
                .messages()
                .iter()
                .any(|line| line.starts_with("skip: ") && line.contains("paused"))
        );
        assert!(registration.is_registered());

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Resume)));
        assert_eq!(message_loop.service().state(), RunState::Active);
        assert!(registration.is_registered());

        assert!(message_loop.dispatch(RuntimeEvent::Trigger));
        assert_eq!(foreground_calls.load(Ordering::SeqCst), 1);
        assert!(registration.is_registered());
    }

    #[test]
    fn paused_trigger_is_ignored_and_resume_centers_once() {
        let foreground_calls = Arc::new(AtomicUsize::new(0));
        let native = CountingNative::new(Arc::clone(&foreground_calls));
        let placed_positions = Arc::clone(&native.placed_positions);
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(native),
            DisabledAutostart,
        );
        let mut message_loop = MessageLoop::new(service);
        let registration = crate::platforms::windows::hotkey::TriggerRegistration::synthetic(true);

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Pause)));
        assert!(registration.is_registered());

        assert!(message_loop.dispatch(RuntimeEvent::Trigger));
        assert!(placed_positions.lock().expect("placement mutex").is_empty());
        assert!(registration.is_registered());

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Resume)));
        assert!(message_loop.dispatch(RuntimeEvent::Trigger));
        let positions = placed_positions.lock().expect("placement mutex");
        assert_eq!(positions.len(), 1);
        assert_eq!((positions[0].x, positions[0].y), (442, 319));
        assert!(registration.is_registered());
    }

    #[test]
    fn tray_actions_and_presentation_use_the_same_service_and_live_state() {
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let initial = crate::platforms::windows::tray::MenuModel::from_service(&service)
            .expect("initial menu");
        let mut message_loop = MessageLoop::new(service).with_tray_state(initial);
        let rendered = Arc::new(Mutex::new(Vec::new()));
        let mut presentation = {
            let rendered = Arc::clone(&rendered);
            move |model: &crate::platforms::windows::tray::MenuModel| -> std::io::Result<()> {
                rendered.lock().expect("rendered mutex").push(model.clone());
                Ok(())
            }
        };

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Pause)));
        let _ = message_loop.sync_tray(&mut presentation);
        assert_eq!(
            rendered
                .lock()
                .expect("rendered mutex")
                .last()
                .expect("rendered")
                .items[0]
                .label,
            "Resume"
        );
        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Resume)));
        let _ = message_loop.sync_tray(&mut presentation);
        assert_eq!(
            rendered
                .lock()
                .expect("rendered mutex")
                .last()
                .expect("rendered")
                .items[0]
                .label,
            "Pause"
        );
        assert_eq!(message_loop.service().state(), RunState::Active);
    }

    #[test]
    fn cli_pause_refreshes_the_tray_snapshot_before_the_reply_is_consumed() {
        use std::sync::mpsc;

        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let initial = crate::platforms::windows::tray::MenuModel::from_service(&service)
            .expect("initial menu");
        let mut message_loop = MessageLoop::new(service).with_tray_state(initial);
        let (reply, response) = mpsc::sync_channel(1);

        assert!(message_loop.dispatch(RuntimeEvent::ControlBytes {
            bytes: b"pause\n".to_vec(),
            reply,
        }));
        assert_eq!(response.recv().expect("pause response").response, b"OK\n");
        assert_eq!(
            message_loop.tray_state().expect("tray state").items[0].label,
            "Resume"
        );
    }

    #[test]
    fn cli_autostart_refreshes_the_tray_check_from_managed_state() {
        use std::sync::mpsc;

        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            StatefulAutostart::default(),
        );
        let initial = crate::platforms::windows::tray::MenuModel::from_service(&service)
            .expect("initial menu");
        assert!(!initial.items[1].checked);
        let mut message_loop = MessageLoop::new(service).with_tray_state(initial);
        let (reply, response) = mpsc::sync_channel(1);

        assert!(message_loop.dispatch(RuntimeEvent::ControlBytes {
            bytes: b"autostart on\n".to_vec(),
            reply,
        }));
        assert_eq!(
            response.recv().expect("autostart response").response,
            b"OK\nautostart: on\n"
        );
        assert!(message_loop.tray_state().expect("tray state").items[1].checked);
    }

    #[test]
    fn failed_cli_control_refreshes_the_tray_snapshot_before_the_reply() {
        use std::sync::mpsc;

        let diagnostics = CapturedDiagnostics::default();
        let service = crate::application::ApplicationService::with_diagnostics(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            FailingAutostart,
            diagnostics,
        );
        let initial = crate::platforms::windows::tray::MenuModel::new(service.state(), false);
        let mut message_loop = MessageLoop::new(service).with_tray_state(initial);
        let (reply, response) = mpsc::sync_channel(1);

        assert!(message_loop.dispatch(RuntimeEvent::ControlBytes {
            bytes: b"autostart on\n".to_vec(),
            reply,
        }));
        assert_eq!(
            response.recv().expect("failure response").response,
            b"ERR\n"
        );
        assert!(!message_loop.tray_state().expect("tray state").items[1].checked);
    }

    #[test]
    fn unmanaged_autostart_keeps_status_and_tray_available_but_rejects_writes() {
        use std::sync::mpsc;

        let diagnostics = CapturedDiagnostics::default();
        let service = crate::application::ApplicationService::with_diagnostics(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            FailingAutostart,
            diagnostics.clone(),
        );
        let initial = crate::platforms::windows::tray::MenuModel::from_service(&service).unwrap();
        assert!(!initial.items[1].checked);
        assert!(
            diagnostics
                .messages()
                .iter()
                .any(|line| line.contains("not managed"))
        );
        let mut message_loop = MessageLoop::new(service).with_tray_state(initial);
        for (command, expected) in [
            (
                "status",
                "OK\nrunning (active)\ntrigger: Ctrl+Alt+C\nautostart: off\n",
            ),
            ("autostart status", "OK\nautostart: off\n"),
            ("autostart on", "ERR\n"),
            ("autostart off", "ERR\n"),
        ] {
            let (reply, response) = mpsc::sync_channel(1);
            assert!(message_loop.dispatch(RuntimeEvent::ControlBytes {
                bytes: format!("{command}\n").into_bytes(),
                reply,
            }));
            assert_eq!(
                response.recv().unwrap().response,
                expected.as_bytes(),
                "{command}"
            );
        }
        assert!(!message_loop.tray_state().expect("tray state").items[1].checked);
    }

    #[test]
    fn failed_tray_refresh_is_logged_and_later_cli_refresh_recovers() {
        use std::sync::mpsc;

        let diagnostics = CapturedDiagnostics::default();
        let autostart = Arc::new(FlakyAutostart::default());
        autostart.fail_status.store(true, Ordering::SeqCst);
        let service = crate::application::ApplicationService::with_diagnostics(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            Arc::clone(&autostart),
            diagnostics.clone(),
        );
        let initial = crate::platforms::windows::tray::MenuModel::new(service.state(), false);
        let mut message_loop = MessageLoop::new(service).with_tray_state(initial.clone());
        let (reply, response) = mpsc::sync_channel(1);

        assert!(message_loop.dispatch(RuntimeEvent::ControlBytes {
            bytes: b"status\n".to_vec(),
            reply,
        }));
        assert_eq!(response.recv().expect("status response").response, b"ERR\n");
        assert_eq!(
            message_loop.tray_state(),
            Some(&initial),
            "a failed refresh must retain the last usable menu"
        );
        assert!(
            diagnostics
                .messages()
                .iter()
                .any(|message| message.contains("failed to refresh tray state")),
            "tray refresh failure must be observable"
        );

        autostart.fail_status.store(false, Ordering::SeqCst);
        let (reply, response) = mpsc::sync_channel(1);
        assert!(message_loop.dispatch(RuntimeEvent::ControlBytes {
            bytes: b"status\n".to_vec(),
            reply,
        }));
        assert_eq!(
            response.recv().expect("recovered status response").response,
            b"OK\nrunning (active)\ntrigger: Ctrl+Alt+C\nautostart: off\n"
        );
        assert_eq!(
            message_loop.tray_state(),
            Some(&crate::platforms::windows::tray::MenuModel::new(
                RunState::Active,
                false
            ))
        );
    }

    #[test]
    fn control_requests_only_read_autostart_when_needed() {
        use crate::application::ApplicationService;
        use std::sync::mpsc;

        let autostart = Arc::new(FlakyAutostart::default());
        let service = ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            Arc::clone(&autostart),
        );
        let initial = crate::platforms::windows::tray::MenuModel::new(service.state(), false);
        let mut runtime = MessageLoop::new(service).with_tray_state(initial);
        for (command, reads) in [
            ("pause", 0),
            ("resume", 0),
            ("invalid", 0),
            ("status", 1),
            ("autostart on", 2),
            ("autostart status", 3),
            ("autostart off", 4),
            ("quit", 4),
        ] {
            let (reply, _response) = mpsc::sync_channel(1);
            runtime.dispatch(RuntimeEvent::ControlBytes {
                bytes: format!("{command}\n").into_bytes(),
                reply,
            });
            assert_eq!(autostart.reads.load(Ordering::SeqCst), reads, "{command}");
        }
    }

    #[test]
    fn pause_resume_and_trigger_keep_the_cached_autostart_value() {
        let diagnostics = CapturedDiagnostics::default();
        let autostart = Arc::new(FlakyAutostart::default());
        autostart.fail_status.store(true, Ordering::SeqCst);
        let service = crate::application::ApplicationService::with_diagnostics(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            Arc::clone(&autostart),
            diagnostics,
        );
        let initial = crate::platforms::windows::tray::MenuModel::new(service.state(), true);
        let mut message_loop = MessageLoop::new(service).with_tray_state(initial);

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Pause)));
        assert_eq!(message_loop.service().state(), RunState::Paused);
        let paused = message_loop.tray_state().unwrap();
        assert_eq!(paused.state, RunState::Paused);
        assert!(paused.items[1].checked);
        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Resume)));
        assert_eq!(message_loop.service().state(), RunState::Active);
        assert_eq!(message_loop.tray_state().unwrap().state, RunState::Active);
        assert!(message_loop.dispatch(RuntimeEvent::Trigger));
        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Quit)));
        assert_eq!(autostart.reads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn failed_direct_service_transition_is_logged_and_core_stays_serviceable() {
        let diagnostics = CapturedDiagnostics::default();
        let service = crate::application::ApplicationService::with_diagnostics(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            FailingAutostart,
            diagnostics.clone(),
        );
        let mut message_loop = MessageLoop::new(service);

        assert!(
            message_loop.dispatch(RuntimeEvent::Control(Request::Autostart(
                crate::application::AutostartRequest::On
            )))
        );
        assert!(
            diagnostics
                .messages()
                .iter()
                .any(|message| message.contains("autostart operation failed")),
            "direct service transition error must be observable"
        );
        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Pause)));
        assert_eq!(message_loop.service().state(), RunState::Paused);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn tray_quit_posts_completion_and_exits_on_the_shared_completion_event() {
        use crate::platforms::windows::control::DispatchOutcome;
        use crate::platforms::windows::hotkey::MessageWindowHandle;

        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let handle = MessageWindowHandle::synthetic(DispatchOutcome::rejected());
        let mut message_loop = MessageLoop::with_message_window(service, handle.clone());

        assert!(
            RuntimeDriver::dispatch(&mut message_loop, RuntimeEvent::Control(Request::Quit)),
            "tray uses the same direct control event as the Trigger/control message path"
        );
        assert_eq!(handle.posted_completions(), 1);
        assert!(message_loop.accepted_quit());
        assert!(!message_loop.message_loop_stopped());
        assert!(!RuntimeDriver::dispatch(
            &mut message_loop,
            RuntimeEvent::IpcWriteComplete
        ));
        assert!(message_loop.message_loop_stopped());
    }

    #[test]
    fn taskbar_recovery_keeps_service_identity_and_does_not_change_hotkey_or_tray_shape() {
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let initial = crate::platforms::windows::tray::MenuModel::new(service.state(), false);
        let mut message_loop = MessageLoop::new(service).with_tray_state(initial);
        let service_ptr = message_loop.service() as *const _;
        let rendered = Arc::new(Mutex::new(Vec::new()));
        let mut presentation = {
            let rendered = Arc::clone(&rendered);
            move |model: &crate::platforms::windows::tray::MenuModel| -> std::io::Result<()> {
                rendered.lock().expect("rendered mutex").push(model.clone());
                Ok(())
            }
        };

        assert!(message_loop.dispatch(RuntimeEvent::TrayTaskbarCreated));
        let _ = message_loop.sync_tray(&mut presentation);
        assert_eq!(message_loop.service() as *const _, service_ptr);
        assert_eq!(message_loop.service().state(), RunState::Active);
        assert_eq!(
            *rendered.lock().expect("rendered mutex"),
            [crate::platforms::windows::tray::MenuModel::new(
                RunState::Active,
                false
            )]
        );
    }

    #[test]
    fn production_taskbar_recovery_failure_keeps_service_and_core_available() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use crate::platforms::windows::tray::{MenuModel, ShellEffect};

        struct FailingTrayShell {
            menus: Rc<RefCell<Vec<MenuModel>>>,
        }

        impl ShellEffect for FailingTrayShell {
            type Icon = ();

            fn load_tray_icon(&self) -> std::io::Result<Self::Icon> {
                Ok(())
            }

            fn register_taskbar_created(&self) -> std::io::Result<u32> {
                Ok(0xC123)
            }

            fn add_icon(&mut self, _icon: &Self::Icon, _callback: u32) -> std::io::Result<()> {
                Ok(())
            }

            fn update_menu(&mut self, menu: &MenuModel) -> std::io::Result<()> {
                self.menus.borrow_mut().push(menu.clone());
                Ok(())
            }

            fn remove_icon(&mut self) {}

            fn update_icon_after_taskbar_created(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::other("Explorer recovery unavailable"))
            }
        }

        impl super::TraySurface for FailingTrayShell {
            fn render(&mut self, model: &MenuModel) -> std::io::Result<()> {
                self.menus.borrow_mut().push(model.clone());
                Ok(())
            }
        }

        impl crate::platforms::windows::hotkey::TrayWindow for FailingTrayShell {
            fn hwnd(&self) -> usize {
                1
            }

            fn callback_message(&self) -> u32 {
                1
            }

            fn choose_action(
                &mut self,
            ) -> std::io::Result<Option<crate::platforms::windows::tray::MenuAction>> {
                Ok(None)
            }

            #[cfg(target_os = "windows")]
            fn refresh_icon(&self) -> std::io::Result<()> {
                Ok(())
            }

            fn recreate_icon(&mut self) -> std::io::Result<()> {
                self.update_icon_after_taskbar_created()
            }
        }

        let diagnostics = CapturedDiagnostics::default();
        let service = crate::application::ApplicationService::with_diagnostics(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
            diagnostics.clone(),
        );
        let initial = MenuModel::from_service(&service).expect("initial menu");
        let mut message_loop = MessageLoop::new(service).with_tray_state(initial);
        let service_ptr = message_loop.service() as *const _;
        let menus = Rc::new(RefCell::new(Vec::new()));
        let mut tray = FailingTrayShell {
            menus: Rc::clone(&menus),
        };

        let registration = crate::platforms::windows::hotkey::TriggerRegistration::synthetic(true);
        assert!(
            super::dispatch_taskbar_created_with(&mut tray, &mut message_loop),
            "TaskbarCreated icon failure must not request core-loop exit"
        );
        assert!(registration.is_registered());
        assert_eq!(message_loop.service() as *const _, service_ptr);
        assert_eq!(message_loop.service().state(), RunState::Active);
        assert_eq!(diagnostics.tray_error_count(), 1);
        assert!(menus.borrow().is_empty());
        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Pause)));
        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Resume)));
        assert!(message_loop.dispatch(RuntimeEvent::Trigger));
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

        assert!(message_loop.dispatch(RuntimeEvent::Trigger));
        assert_eq!(message_loop.service().state(), RunState::Active);
        assert_eq!(diagnostics.messages().len(), 1);
        assert!(message_loop.dispatch(RuntimeEvent::Trigger));
        assert_eq!(message_loop.service().state(), RunState::Active);
        assert_eq!(diagnostics.messages().len(), 2);
    }

    #[test]
    fn direct_quit_waits_for_completion_before_ending_the_message_loop() {
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let mut message_loop = MessageLoop::new(service);

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Quit)));
        assert!(message_loop.service().shutdown().requested());
        assert!(!message_loop.dispatch(RuntimeEvent::IpcWriteComplete));
        assert!(message_loop.message_loop_stopped());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn direct_quit_posts_a_completion_event_even_without_a_pipe_reply() {
        use crate::platforms::windows::control::DispatchOutcome;
        use crate::platforms::windows::hotkey::MessageWindowHandle;

        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let handle = MessageWindowHandle::synthetic(DispatchOutcome::rejected());
        let mut message_loop = MessageLoop::with_message_window(service, handle.clone());

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Quit)));
        assert_eq!(handle.posted_completions(), 1);
        assert!(!message_loop.dispatch(RuntimeEvent::IpcWriteComplete));
        assert!(message_loop.message_loop_stopped());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn direct_quit_completion_failure_requests_fallback_loop_stop() {
        use crate::platforms::windows::control::DispatchOutcome;
        use crate::platforms::windows::hotkey::MessageWindowHandle;

        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let handle = MessageWindowHandle::synthetic(DispatchOutcome::rejected());
        handle.fail_completion_posts();
        let mut message_loop = MessageLoop::with_message_window(service, handle.clone());

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Quit)));
        assert_eq!(handle.stopped_loops(), 1);
        assert!(!message_loop.message_loop_stopped());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn direct_quit_exits_when_completion_and_fallback_stop_fail() {
        use crate::platforms::windows::control::DispatchOutcome;
        use crate::platforms::windows::hotkey::MessageWindowHandle;

        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let handle = MessageWindowHandle::synthetic(DispatchOutcome::rejected());
        handle.fail_completion_posts();
        handle.fail_stop_loops();
        let mut message_loop = MessageLoop::with_message_window(service, handle);

        assert!(!message_loop.dispatch(RuntimeEvent::Control(Request::Quit)));
    }

    #[test]
    fn accepted_quit_exits_when_the_ipc_receiver_has_timed_out() {
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let mut runtime = MessageLoop::new(service);
        let (reply, receiver) = std::sync::mpsc::sync_channel(0);
        drop(receiver);
        assert!(!runtime.dispatch(RuntimeEvent::ControlBytes {
            bytes: b"quit\n".to_vec(),
            reply
        }));
        assert!(runtime.message_loop_stopped());
        assert!(runtime.service().shutdown().requested());
    }

    #[test]
    fn quit_reply_is_sent_before_the_message_loop_observes_write_completion() {
        use std::sync::mpsc;

        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let mut message_loop = MessageLoop::new(service);
        let (reply, response) = mpsc::sync_channel(1);

        assert!(message_loop.dispatch(RuntimeEvent::ControlBytes {
            bytes: b"quit\n".to_vec(),
            reply,
        }));
        let response = response.recv().expect("accepted quit reply");
        assert_eq!(response.response, b"OK\n");
        assert!(response.quit_accepted);
        assert!(message_loop.accepted_quit());
        assert!(message_loop.service().shutdown().requested());
        assert!(!message_loop.dispatch(RuntimeEvent::IpcWriteComplete));
        assert!(message_loop.service().shutdown().requested());
    }

    #[test]
    fn accepted_quit_hotkey_does_not_end_the_message_loop() {
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let mut message_loop = MessageLoop::new(service);
        let (reply, response) = std::sync::mpsc::sync_channel(1);

        assert!(message_loop.dispatch(RuntimeEvent::ControlBytes {
            bytes: b"quit\n".to_vec(),
            reply,
        }));
        let accepted = response.recv().expect("accepted quit response");
        assert!(accepted.quit_accepted);

        assert!(message_loop.dispatch(RuntimeEvent::Trigger));
        assert!(message_loop.accepted_quit());
        assert!(message_loop.service().shutdown().requested());
    }

    #[test]
    fn quit_cleanup_continues_after_one_step_fails() {
        use crate::platforms::windows::control::CloseGateProbe;

        struct Effect {
            result: std::io::Result<()>,
        }
        impl super::CleanupStep for Effect {
            fn run(&mut self) -> std::io::Result<()> {
                self.result
                    .as_ref()
                    .map(|_| ())
                    .map_err(|error| std::io::Error::new(error.kind(), error.to_string()))
            }
        }

        let mut hotkey = Effect {
            result: Err(std::io::Error::other("hotkey release failed")),
        };
        let mut ipc = CloseGateProbe::default();
        let mut singleton = Effect { result: Ok(()) };
        let diagnostics = CapturedDiagnostics::default();
        let attempted =
            super::cleanup_quit_sequence(&mut hotkey, &mut ipc, &mut singleton, |step, error| {
                diagnostics.control_error(&format!("{step}: {error}"))
            });
        assert_eq!(attempted.len(), 3);
        assert!(ipc.closed());
        assert_eq!(
            diagnostics.messages(),
            ["release hotkey: hotkey release failed"]
        );
    }

    #[test]
    fn repeated_quit_does_not_end_the_message_loop_before_completion() {
        let service = crate::application::ApplicationService::new(
            WindowsWindowSystem::new(CountingNative::new(Arc::default())),
            DisabledAutostart,
        );
        let mut message_loop = MessageLoop::new(service);

        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Quit)));
        assert!(message_loop.dispatch(RuntimeEvent::Control(Request::Quit)));
        assert!(message_loop.service().shutdown().requested());
        assert!(!message_loop.dispatch(RuntimeEvent::IpcWriteComplete));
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
                identity: NativeWindowHandle(7),
                state: NativeWindowFacts::APPLICATION,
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
                display_id: 0x1001,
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
                _window: usize,
                _target: MoveTarget,
            ) -> Result<(), SystemError> {
                unreachable!()
            }
        }
        let service = crate::application::ApplicationService::new(Minimal, DisabledAutostart);
        dispatch_trigger(&service);
    }
}
