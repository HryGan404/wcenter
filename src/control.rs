//! Session D-Bus single-instance ownership and control adapter.

use std::sync::Arc;

use dbus::blocking::{BlockingSender, Connection};
use dbus::ffidisp::Connection as FfiConnection;
use dbus::message::{Message, MessageType};

use crate::application::{ApplicationService, Request, Response, RunState, ServiceError};
use crate::system::WindowSystem;

pub const SERVICE_NAME: &str = "org.wcenter.Wcenter";
pub const OBJECT_PATH: &str = "/org/wcenter/Wcenter";
pub const INTERFACE: &str = "org.wcenter.Control1";

#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error("cannot connect to the current user D-Bus session bus: {0}")]
    Dbus(#[from] dbus::Error),
    #[error("control request failed: {0}")]
    Service(#[from] ServiceError),
    #[error("invalid control request")]
    InvalidRequest,
}

pub enum Ownership {
    Acquired(FfiConnection),
    AlreadyRunning,
}

/// Must be called before X11 grab or any other initialization.
pub fn acquire_singleton_name() -> Result<Ownership, ControlError> {
    let _connection = Connection::new_session()?;
    let ffidisp = FfiConnection::new_session()?;
    let request = Message::call_with_args(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        (SERVICE_NAME, 4u32),
    );
    let (reply,): (u32,) = ffidisp
        .send_with_reply_and_block(request, 5000)?
        .read_all()
        .map_err(|error| ControlError::Dbus(dbus::Error::new_failed(&error.to_string())))?;
    match reply {
        1 | 4 => Ok(Ownership::Acquired(ffidisp)),
        2 | 3 => Ok(Ownership::AlreadyRunning),
        _ => Err(ControlError::Dbus(dbus::Error::new_failed(
            "D-Bus returned an invalid RequestName reply",
        ))),
    }
}

pub fn release_singleton_name(connection: &FfiConnection) {
    let request = Message::call_with_args(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ReleaseName",
        (SERVICE_NAME,),
    );
    let _ = connection.send_with_reply_and_block(request, 1000);
}

pub fn request_from_member(member: &str) -> Result<Request, ControlError> {
    match member {
        "Pause" => Ok(Request::Pause),
        "Resume" => Ok(Request::Resume),
        "Status" => Ok(Request::Status),
        "Quit" => Ok(Request::Quit),
        _ => Err(ControlError::InvalidRequest),
    }
}

/// A D-Bus call is translated once to a Request; adapters never mutate state.
pub fn control_call<W: WindowSystem>(
    service: &ApplicationService<W>,
    message: &Message,
) -> Result<Message, ControlError> {
    let member = message
        .member()
        .ok_or(ControlError::InvalidRequest)?
        .to_string();
    let request = request_from_member(&member)?;
    let response = service.request(request)?;
    Ok(render_response(message, response))
}

pub fn render_response(call: &Message, response: Response) -> Message {
    match response {
        Response::Paused | Response::Resumed | Response::Quit => call.method_return(),
        Response::Status { state, autostart } => call
            .method_return()
            .append2(run_state_label(state), autostart),
        Response::Centered(_) => call.method_return(),
    }
}

pub fn run_state_label(state: RunState) -> &'static str {
    match state {
        RunState::Active => "active",
        RunState::Paused => "paused",
    }
}

pub type SharedService<W> = Arc<ApplicationService<W>>;

/// Runs the blocking object-path dispatcher until Quit is accepted.
pub fn serve<W: WindowSystem>(
    connection: &FfiConnection,
    service: SharedService<W>,
) -> Result<(), ControlError> {
    connection.register_object_path(OBJECT_PATH)?;
    loop {
        let Some(message) = connection.incoming(100).next() else {
            continue;
        };
        if message.msg_type() != MessageType::MethodCall
            || message.path().is_none_or(|path| &*path != OBJECT_PATH)
            || message
                .interface()
                .is_none_or(|interface| &*interface != INTERFACE)
        {
            continue;
        }
        let reply = control_call(&service, &message)?;
        let quit = message.member().is_some_and(|member| &*member == "Quit");
        connection.send(reply).map_err(|_| {
            ControlError::Dbus(dbus::Error::new_failed("failed to send control reply"))
        })?;
        if quit {
            return Ok(());
        }
    }
}

pub fn call_control(member: &str) -> Result<Message, ControlError> {
    let connection = Connection::new_session()?;
    let message = Message::new_method_call(SERVICE_NAME, OBJECT_PATH, INTERFACE, member)
        .map_err(|error| ControlError::Dbus(dbus::Error::new_failed(&error)))?;
    connection
        .send_with_reply_and_block(message, std::time::Duration::from_secs(5))
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::Rect;
    use crate::system::{ActiveWindow, SystemError};

    struct NoopWindowSystem;

    impl WindowSystem for NoopWindowSystem {
        fn snapshot_active_window(&self) -> Result<Option<ActiveWindow>, SystemError> {
            Err(SystemError::X11("unexpected Trigger".into()))
        }

        fn current_work_area(&self) -> Result<Rect, SystemError> {
            Ok(Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            })
        }

        fn move_window_keep_size(&self, _window: u32, _target: Rect) -> Result<(), SystemError> {
            Err(SystemError::X11("unexpected move".into()))
        }
    }

    #[test]
    fn control_members_map_to_the_shared_service() {
        let service = ApplicationService::new(NoopWindowSystem);

        assert_eq!(
            request_from_member("Pause").expect("pause request"),
            Request::Pause
        );
        assert_eq!(
            request_from_member("Resume").expect("resume request"),
            Request::Resume
        );
        assert_eq!(
            request_from_member("Status").expect("status request"),
            Request::Status
        );
        assert_eq!(
            request_from_member("Quit").expect("quit request"),
            Request::Quit
        );
        assert!(matches!(
            request_from_member("Center"),
            Err(ControlError::InvalidRequest)
        ));
        service
            .request(request_from_member("Pause").expect("pause request"))
            .expect("pause succeeds");
        assert_eq!(service.state(), RunState::Paused);
    }

    #[test]
    fn status_state_is_rendered_with_the_fixed_public_vocabulary() {
        assert_eq!(run_state_label(RunState::Active), "active");
        assert_eq!(run_state_label(RunState::Paused), "paused");
    }

    #[test]
    fn status_round_trips_the_service_state_and_autostart_flag() {
        let mut call = Message::new_method_call(SERVICE_NAME, OBJECT_PATH, INTERFACE, "Status")
            .expect("valid method call");
        call.set_serial(7);
        let reply = render_response(
            &call,
            Response::Status {
                state: RunState::Paused,
                autostart: true,
            },
        );
        let (state, autostart) = reply.get2::<&str, bool>();
        assert_eq!(state, Some("paused"));
        assert_eq!(autostart, Some(true));
    }
}
