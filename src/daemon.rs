//! Resident application composition.

use std::sync::Arc;
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::Event;

use crate::application::{ApplicationService, Request};
use crate::autostart::XdgAutostart;
use crate::control::{self, Ownership};
use crate::logging::Diagnostics;
use crate::system::WindowSystem;
use crate::x11::{X11Error, X11WindowSystem};

#[derive(Debug, thiserror::Error)]
pub enum StartupError {
    #[error("{0}")]
    Control(#[from] control::ControlError),
    #[error("{0}")]
    X11(#[from] X11Error),
}

#[derive(Debug)]
pub struct StartupFailure {
    pub error: StartupError,
    pub diagnosed: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("{0}")]
    Control(#[from] control::ControlError),
    #[error("{0}")]
    X11(#[from] X11Error),
}

#[derive(Debug)]
pub struct RuntimeFailure {
    pub error: RuntimeError,
    pub diagnosed: bool,
}

pub enum Startup {
    Started(Resident),
    AlreadyRunning,
}

pub struct Resident {
    service: Arc<ApplicationService<Arc<X11WindowSystem>>>,
    _window_system: Arc<X11WindowSystem>,
    connection: dbus::ffidisp::Connection,
    _tray: Option<crate::tray::TrayRuntime<Arc<X11WindowSystem>>>,
}

struct TeeDiagnostics(Arc<crate::logging::FileDiagnostics>);

impl Diagnostics for TeeDiagnostics {
    fn diagnostic(&self, message: &str) {
        self.0.diagnostic(message);
    }

    fn started(&self) {
        self.0.started();
    }

    fn stopped(&self) {
        self.0.stopped();
    }

    fn paused(&self) {
        self.0.paused();
    }

    fn resumed(&self) {
        self.0.resumed();
    }

    fn trigger_registered(&self) {
        self.0.trigger_registered();
    }

    fn trigger_registration_failed(&self, error: &str) {
        self.0.trigger_registration_failed(error);
    }

    fn trigger_succeeded(&self, outcome: crate::application::TriggerOutcome) {
        self.0.trigger_succeeded(outcome);
    }

    fn trigger_skipped(&self, window: Option<u32>, reason: &str) {
        self.0.trigger_skipped(window, reason);
    }

    fn x11_warning(&self, message: &str) {
        self.0.x11_warning(message);
    }

    fn x11_error(&self, error: &str) {
        self.0.x11_error(error);
    }

    fn dbus_error(&self, error: &str) {
        self.0.dbus_error(error);
    }

    fn tray_error(&self, error: &str) {
        self.0.tray_error(error);
    }

    fn autostart_error(&self, error: &str) {
        self.0.autostart_error(error);
    }
}

impl Resident {
    pub fn service(&self) -> Arc<ApplicationService<Arc<X11WindowSystem>>> {
        Arc::clone(&self.service)
    }

    fn handle_trigger_event(&self, event: &Event) {
        process_trigger_event(
            &self.service,
            self.service.window_system().trigger_key_press(event),
        );
    }
}

impl Drop for Resident {
    fn drop(&mut self) {
        self.service.stopped();
        // A replacement may acquire the name immediately. Make its Trigger
        // available before another process can decide it is safe to start.
        self.service.window_system().ungrab_trigger();
        control::release_singleton_name(&self.connection);
    }
}

/// Ownership acquisition is intentionally first. A duplicate process must
/// not touch X11 or the Trigger.
pub fn start() -> Result<Startup, StartupFailure> {
    let diagnostics = Arc::new(crate::logging::FileDiagnostics::from_environment());
    let connection = match control::acquire_singleton_name() {
        Ok(Ownership::AlreadyRunning) => return Ok(Startup::AlreadyRunning),
        Ok(Ownership::Acquired(connection)) => connection,
        Err(error) => {
            diagnostics.dbus_error(&error.to_string());
            return Err(StartupFailure {
                error: StartupError::Control(error),
                diagnosed: true,
            });
        }
    };
    let window_system = match X11WindowSystem::connect_and_grab() {
        Ok(window_system) => window_system,
        Err(error) => {
            if matches!(error, X11Error::TriggerConflict) {
                diagnostics.trigger_registration_failed(&error.to_string());
            } else {
                diagnostics.x11_error(&error.to_string());
            }
            return Err(StartupFailure {
                error: StartupError::X11(error),
                diagnosed: true,
            });
        }
    };
    let window_system = Arc::new(window_system);
    let service_primary = Arc::clone(&diagnostics);
    let service = Arc::new(ApplicationService::with_diagnostics(
        Arc::clone(&window_system),
        XdgAutostart::from_environment(),
        TeeDiagnostics(service_primary),
    ));
    let host = crate::tray::probe_host_state();
    let tray = match crate::tray::initialize_with_host_state(Arc::clone(&service), host) {
        Ok(initialization) => initialization.into_runtime(),
        Err(error) => {
            diagnostics.tray_error(&format!(
                "initialization failed; continuing without tray: {error}"
            ));
            None
        }
    };
    if host == crate::tray::HostState::Missing {
        diagnostics
            .diagnostic("warning: StatusNotifier host is unavailable; continuing without tray");
    }
    service.started();
    Ok(Startup::Started(Resident {
        service,
        _window_system: window_system,
        connection,
        _tray: tray,
    }))
}

/// The daemon's event pump stays in this composition layer. X11 ownership and
/// state remain behind the one service seam.
pub fn run(resident: Resident) -> Result<(), RuntimeFailure> {
    let service = resident.service();
    let connection = service.window_system().connection();
    resident
        .connection
        .register_object_path(control::OBJECT_PATH)
        .map_err(|error| RuntimeFailure {
            error: RuntimeError::Control(control::ControlError::Dbus(error)),
            diagnosed: false,
        })?;
    loop {
        if let Some(tray) = &resident._tray {
            tray.pump();
            if tray.quit_requested() {
                return Ok(());
            }
        }
        if let Some(message) = resident.connection.incoming(100).next() {
            if message
                .path()
                .is_none_or(|path| &*path != control::OBJECT_PATH)
            {
                continue;
            }
            if message
                .interface()
                .is_none_or(|interface| &*interface != control::INTERFACE)
            {
                continue;
            }
            if message
                .member()
                .is_some_and(|member| !control::is_control_member(&member))
            {
                service.diagnostics().dbus_error(&format!(
                    "unsupported control member {:?}",
                    message.member()
                ));
            }
            let (reply, quit) = dispatch_control_message(&service, &message);
            if reply.msg_type() == dbus::MessageType::Error {
                service.diagnostics().dbus_error(&format!(
                    "control member {:?} returned an error",
                    message.member()
                ));
            }
            if let Some(tray) = &resident._tray {
                tray.refresh();
            }
            resident.connection.send(reply).map_err(|_| {
                let error = dbus::Error::new_failed("failed to send control reply");
                service.diagnostics().dbus_error(&error.to_string());
                RuntimeFailure {
                    error: RuntimeError::Control(control::ControlError::Dbus(error)),
                    diagnosed: true,
                }
            })?;
            if quit {
                return Ok(());
            }
        }
        if !resident.connection.is_connected() {
            let error = dbus::Error::new_failed("D-Bus session connection was disconnected");
            service
                .diagnostics()
                .diagnostic(&format!("D-Bus event loop failed: {error}"));
            return Err(RuntimeFailure {
                error: RuntimeError::Control(control::ControlError::Dbus(error)),
                diagnosed: true,
            });
        }
        let event = match connection.poll_for_event() {
            Ok(event) => event,
            Err(error) => {
                let error = X11Error::Connection(error);
                service
                    .diagnostics()
                    .diagnostic(&format!("X11 event loop failed: {error}"));
                return Err(RuntimeFailure {
                    error: RuntimeError::X11(error),
                    diagnosed: true,
                });
            }
        };
        if let Some(event) = event {
            resident.handle_trigger_event(&event);
        }
        loop {
            match connection.poll_for_event() {
                Ok(Some(event)) => resident.handle_trigger_event(&event),
                Ok(None) => break,
                Err(error) => {
                    let error = X11Error::Connection(error);
                    service
                        .diagnostics()
                        .diagnostic(&format!("X11 event loop failed: {error}"));
                    return Err(RuntimeFailure {
                        error: RuntimeError::X11(error),
                        diagnosed: true,
                    });
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn dispatch_control_message<W: WindowSystem>(
    service: &ApplicationService<W>,
    message: &dbus::Message,
) -> (dbus::Message, bool) {
    let reply = control::process_message(service, message);
    let quit = control::request_quits(message, &reply);
    (reply, quit)
}

fn process_trigger_event<W: WindowSystem>(
    service: &ApplicationService<W>,
    result: Result<bool, X11Error>,
) {
    let trigger = match result {
        Ok(trigger) => trigger,
        Err(error) => {
            service.diagnostics().x11_error(&error.to_string());
            return;
        }
    };
    if !trigger {
        return;
    }
    let _ = service.request(Request::Trigger);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{Rect, Response};
    use crate::autostart::{Autostart, AutostartError};
    use crate::logging::Diagnostics;
    use crate::system::{
        ActiveWindow, MoveTarget, SystemError, WindowSystem, WorkAreaCandidate, WorkAreaSnapshot,
        WorkAreaSource,
    };

    struct NoopWindowSystem;

    struct NoopAutostart;

    impl Autostart for NoopAutostart {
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

    impl WindowSystem for NoopWindowSystem {
        fn snapshot_active_window(&self) -> Result<Option<ActiveWindow>, SystemError> {
            Ok(None)
        }

        fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError> {
            Ok(WorkAreaSnapshot {
                candidates: vec![WorkAreaCandidate {
                    index: 0,
                    rect: Rect {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                    },
                }],
                primary_index: None,
                source: WorkAreaSource::NetCurrentDesktop,
                source_fallback: None,
                diagnostics: Vec::new(),
            })
        }

        fn move_window_keep_size(
            &self,
            _window: u32,
            _target: MoveTarget,
        ) -> Result<(), SystemError> {
            Ok(())
        }
    }

    #[test]
    fn unknown_control_member_returns_an_error_without_quitting() {
        let service = ApplicationService::new(NoopWindowSystem, NoopAutostart);
        let mut call = dbus::Message::new_method_call(
            control::SERVICE_NAME,
            control::OBJECT_PATH,
            control::INTERFACE,
            "Center",
        )
        .expect("valid method call");
        call.set_serial(1);

        let (reply, quit) = dispatch_control_message(&service, &call);

        assert_eq!(reply.msg_type(), dbus::MessageType::Error);
        assert!(!quit);
        let mut reply = reply;
        let error = reply
            .as_result()
            .expect_err("unknown member reply is an error");
        assert_eq!(
            error.name(),
            Some("org.freedesktop.DBus.Error.UnknownMethod")
        );
    }

    #[test]
    fn status_is_served_and_only_quit_requests_termination() {
        let service = ApplicationService::new(NoopWindowSystem, NoopAutostart);
        let mut status = dbus::Message::new_method_call(
            control::SERVICE_NAME,
            control::OBJECT_PATH,
            control::INTERFACE,
            "Status",
        )
        .expect("valid method call");
        status.set_serial(2);
        let (reply, quit) = dispatch_control_message(&service, &status);
        assert_eq!(reply.msg_type(), dbus::MessageType::MethodReturn);
        assert!(!quit);
        assert_eq!(reply.get2::<&str, bool>(), (Some("active"), Some(false)));

        let mut quit_call = dbus::Message::new_method_call(
            control::SERVICE_NAME,
            control::OBJECT_PATH,
            control::INTERFACE,
            "Quit",
        )
        .expect("valid method call");
        quit_call.set_serial(3);
        let (reply, quit) = dispatch_control_message(&service, &quit_call);
        assert_eq!(reply.msg_type(), dbus::MessageType::MethodReturn);
        assert!(quit);
    }

    #[test]
    fn trigger_processing_failure_is_logged_without_stopping_the_daemon() {
        let error = X11Error::Operation("allow-events probe failure".into());
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let messages = std::sync::Arc::clone(&captured);
        let sink: crate::logging::DiagnosticSink = std::sync::Arc::new(move |message| {
            messages
                .lock()
                .expect("diagnostic capture mutex poisoned")
                .push(message.to_owned());
        });

        let service = ApplicationService::with_diagnostics(
            NoopWindowSystem,
            NoopAutostart,
            TestDiagnostics(sink),
        );
        process_trigger_event(&service, Err(error));
        assert!(matches!(
            service.request(Request::Status),
            Ok(Response::Status { .. })
        ));
        let messages = captured
            .lock()
            .expect("diagnostic capture mutex poisoned")
            .clone();
        assert_eq!(messages.len(), 1);
        assert!(messages[0].contains("trigger processing failed"));
        assert!(messages[0].contains("allow-events probe failure"));
    }

    #[test]
    fn successful_trigger_processing_result_is_forwarded_for_dispatch() {
        let service = ApplicationService::with_diagnostics(
            NoopWindowSystem,
            NoopAutostart,
            TestDiagnostics(std::sync::Arc::new(|_| {})),
        );
        process_trigger_event(&service, Ok(false));
        assert_eq!(service.state(), crate::application::RunState::Active);
    }

    struct TestDiagnostics(crate::logging::DiagnosticSink);

    impl Diagnostics for TestDiagnostics {
        fn started(&self) {}
        fn stopped(&self) {}
        fn paused(&self) {}
        fn resumed(&self) {}
        fn trigger_registered(&self) {}
        fn trigger_registration_failed(&self, _error: &str) {}
        fn trigger_succeeded(&self, _outcome: crate::application::TriggerOutcome) {}
        fn trigger_skipped(&self, _window: Option<u32>, _reason: &str) {}
        fn x11_warning(&self, _message: &str) {}
        fn x11_error(&self, error: &str) {
            (self.0)(&format!("trigger processing failed: {error}"));
        }
        fn dbus_error(&self, _error: &str) {}
        fn tray_error(&self, _error: &str) {}
        fn autostart_error(&self, _error: &str) {}
    }
}
