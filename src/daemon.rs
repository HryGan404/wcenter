//! Resident application composition.

use std::sync::Arc;
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::Event;

use crate::application::{ApplicationService, Request, Response};
use crate::autostart::XdgAutostart;
use crate::control::{self, Ownership};
use crate::system::WindowSystem;
use crate::x11::{X11Error, X11WindowSystem};

#[derive(Debug, thiserror::Error)]
pub enum StartupError {
    #[error("{0}")]
    Control(#[from] control::ControlError),
    #[error("{0}")]
    X11(#[from] X11Error),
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

impl Resident {
    pub fn service(&self) -> Arc<ApplicationService<Arc<X11WindowSystem>>> {
        Arc::clone(&self.service)
    }

    fn handle_trigger_event(&self, event: &Event, sink: &crate::logging::DiagnosticSink) {
        process_trigger_event(
            &self.service,
            self.service.window_system().trigger_key_press(event),
            sink,
        );
    }
}

impl Drop for Resident {
    fn drop(&mut self) {
        // A replacement may acquire the name immediately. Make its Trigger
        // available before another process can decide it is safe to start.
        self.service.window_system().ungrab_trigger();
        control::release_singleton_name(&self.connection);
    }
}

/// Ownership acquisition is intentionally first. A duplicate process must
/// not touch X11 or the Trigger.
pub fn start() -> Result<Startup, StartupError> {
    let connection = match control::acquire_singleton_name()? {
        Ownership::AlreadyRunning => return Ok(Startup::AlreadyRunning),
        Ownership::Acquired(connection) => connection,
    };
    let window_system = Arc::new(X11WindowSystem::connect_and_grab()?);
    crate::logging::diagnostic("started; trigger Ctrl+Alt+C registered");
    let autostart = XdgAutostart::from_environment();
    let service = Arc::new(ApplicationService::new(
        Arc::clone(&window_system),
        autostart,
    ));
    let host = crate::tray::probe_host_state();
    let tray = match crate::tray::initialize_with_host_state(Arc::clone(&service), host) {
        Ok(initialization) => initialization.into_runtime(),
        Err(error) => {
            crate::logging::diagnostic(&format!(
                "warning: tray initialization failed; continuing without tray: {error}"
            ));
            None
        }
    };
    if host == crate::tray::HostState::Missing {
        crate::logging::diagnostic(
            "warning: StatusNotifier host is unavailable; continuing without tray",
        );
    }
    Ok(Startup::Started(Resident {
        service,
        _window_system: window_system,
        connection,
        _tray: tray,
    }))
}

/// The daemon's event pump stays in this composition layer. X11 ownership and
/// state remain behind the one service seam.
pub fn run(resident: Resident) -> Result<(), StartupError> {
    let service = resident.service();
    let connection = service.window_system().connection();
    let sink: crate::logging::DiagnosticSink = Arc::new(crate::logging::diagnostic);
    resident
        .connection
        .register_object_path(control::OBJECT_PATH)
        .map_err(|error| StartupError::Control(control::ControlError::Dbus(error)))?;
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
            let member = message.member().map(|member| member.to_string());
            crate::logging::diagnostic(&format!(
                "control request: {}",
                member.as_deref().unwrap_or("<unknown>")
            ));
            let (reply, quit) = dispatch_control_message(&service, &message);
            if let Some(tray) = &resident._tray {
                tray.refresh();
            }
            resident.connection.send(reply).map_err(|_| {
                StartupError::Control(control::ControlError::Dbus(dbus::Error::new_failed(
                    "failed to send control reply",
                )))
            })?;
            if quit {
                return Ok(());
            }
        }
        while let Some(event) = connection
            .poll_for_event()
            .map_err(|error| StartupError::X11(X11Error::Connection(error)))?
        {
            resident.handle_trigger_event(&event, &sink);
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
    sink: &crate::logging::DiagnosticSink,
) {
    let trigger = match result {
        Ok(trigger) => trigger,
        Err(error) => {
            crate::x11::log_trigger_processing_error(&error, sink);
            return;
        }
    };
    if !trigger {
        return;
    }
    match service.request(Request::Trigger) {
        Ok(Response::Centered(Some(outcome))) => {
            sink(&format!(
                "trigger window={} original=({}, {}, {}, {}) target=({}, {}, {}, {})",
                outcome.window,
                outcome.original.x,
                outcome.original.y,
                outcome.original.width,
                outcome.original.height,
                outcome.target.x,
                outcome.target.y,
                outcome.target.width,
                outcome.target.height,
            ));
            sink(&format!(
                "trigger work_area={} rect=({}, {}, {}, {}) source={:?} source_fallback={:?} selection_fallback={:?}",
                outcome.work_area.candidate.index,
                outcome.work_area.candidate.rect.x,
                outcome.work_area.candidate.rect.y,
                outcome.work_area.candidate.rect.width,
                outcome.work_area.candidate.rect.height,
                outcome.work_area_source,
                outcome.work_area_source_fallback,
                outcome.work_area.fallback,
            ));
        }
        Ok(Response::Skipped(reason)) => {
            sink(&format!("trigger skipped: {}", reason.diagnostic()));
        }
        Ok(_) => {}
        Err(error) => sink(&format!("trigger failed: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::Rect;
    use crate::autostart::{Autostart, AutostartError};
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

        let service = ApplicationService::new(NoopWindowSystem, NoopAutostart);
        process_trigger_event(&service, Err(error), &sink);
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
        let sink: crate::logging::DiagnosticSink = std::sync::Arc::new(|_| {});
        let service = ApplicationService::new(NoopWindowSystem, NoopAutostart);
        process_trigger_event(&service, Ok(false), &sink);
        assert_eq!(service.state(), crate::application::RunState::Active);
    }
}
