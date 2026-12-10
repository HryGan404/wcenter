//! Resident application composition.

use std::sync::Arc;
use std::time::Duration;

use x11rb::connection::Connection;

use crate::application::ApplicationService;
use crate::control::{self, Ownership};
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
    service: Arc<ApplicationService<X11WindowSystem>>,
    connection: dbus::ffidisp::Connection,
}

impl Resident {
    pub fn service(&self) -> Arc<ApplicationService<X11WindowSystem>> {
        Arc::clone(&self.service)
    }
}

impl Drop for Resident {
    fn drop(&mut self) {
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
    let window_system = X11WindowSystem::connect_and_grab()?;
    crate::logging::diagnostic("started; trigger Ctrl+Alt+C registered");
    Ok(Startup::Started(Resident {
        service: Arc::new(ApplicationService::new(window_system)),
        connection,
    }))
}

/// The daemon's event pump stays in this composition layer. X11 ownership and
/// state remain behind the one service seam.
pub fn run(resident: Resident) -> Result<(), StartupError> {
    let service = resident.service();
    let connection = service.window_system().connection();
    resident
        .connection
        .register_object_path(control::OBJECT_PATH)
        .map_err(|error| StartupError::Control(control::ControlError::Dbus(error)))?;
    loop {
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
            let reply = control::control_call(&service, &message)?;
            resident.connection.send(reply).map_err(|_| {
                StartupError::Control(control::ControlError::Dbus(dbus::Error::new_failed(
                    "failed to send control reply",
                )))
            })?;
            if member.as_deref() == Some("Quit") {
                return Ok(());
            }
        }
        while let Some(event) = connection
            .poll_for_event()
            .map_err(|error| StartupError::X11(X11Error::Connection(error)))?
        {
            if service.window_system().is_trigger_key_press(&event) {
                match service.trigger() {
                    Ok(crate::application::Response::Centered(Some(outcome))) => {
                        crate::logging::diagnostic(&format!(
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
                    }
                    Ok(_) => crate::logging::diagnostic("trigger skipped"),
                    Err(error) => {
                        crate::logging::diagnostic(&format!("trigger failed: {error}"));
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
