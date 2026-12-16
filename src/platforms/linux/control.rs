//! Session D-Bus single-instance ownership and control adapter.

use std::sync::Arc;

use dbus::blocking::{BlockingSender, Connection};
use dbus::ffidisp::Connection as FfiConnection;
use dbus::message::{Message, MessageType};
use dbus::strings::ErrorName;

use crate::application::{
    ApplicationService, AutostartRequest, Request, Response, RunState, ServiceError,
};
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
        "AutostartStatus" => Ok(Request::Autostart(AutostartRequest::Status)),
        "EnableAutostart" => Ok(Request::Autostart(AutostartRequest::On)),
        "DisableAutostart" => Ok(Request::Autostart(AutostartRequest::Off)),
        "Quit" => Ok(Request::Quit),
        _ => Err(ControlError::InvalidRequest),
    }
}

pub fn is_control_member(member: &str) -> bool {
    request_from_member(member).is_ok()
}

pub fn autostart_member(operation: AutostartRequest) -> &'static str {
    match operation {
        AutostartRequest::On => "EnableAutostart",
        AutostartRequest::Off => "DisableAutostart",
        AutostartRequest::Status => "AutostartStatus",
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
    let response = service.request(request).inspect_err(|error| {
        service.diagnostics().control_error(&error.to_string());
    })?;
    Ok(render_response(message, response))
}

pub fn render_response(call: &Message, response: Response) -> Message {
    match response {
        Response::Paused | Response::Resumed | Response::Quit => call.method_return(),
        Response::Status { state, autostart } => call
            .method_return()
            .append2(run_state_label(state), autostart),
        Response::Autostart(autostart) => call.method_return().append1(autostart),
        Response::Centered(_) | Response::Skipped(_) => call.method_return(),
    }
}

pub fn run_state_label(state: RunState) -> &'static str {
    match state {
        RunState::Active => "active",
        RunState::Paused => "paused",
    }
}

pub type SharedService<W> = Arc<ApplicationService<W>>;

/// Handles one control-path method call. Invalid or failed control requests are
/// returned as method errors so the serving loop can remain alive.
pub fn process_message<W: WindowSystem>(
    service: &ApplicationService<W>,
    message: &Message,
) -> Message {
    match control_call(service, message) {
        Ok(reply) => reply,
        Err(ControlError::InvalidRequest) => {
            let error_name = ErrorName::new("org.freedesktop.DBus.Error.UnknownMethod")
                .expect("static D-Bus error name is valid");
            let error_message = std::ffi::CString::new("unknown control method")
                .expect("static D-Bus error message has no NUL");
            message.error(&error_name, &error_message)
        }
        Err(error) => render_error_message(message, &error),
    }
}

fn render_error_message(call: &Message, error: &ControlError) -> Message {
    let error_name =
        ErrorName::new("org.freedesktop.DBus.Error.Failed").expect("static D-Bus name is valid");
    let error_message = std::ffi::CString::new(error.to_string())
        .expect("control error message must not contain NUL");
    call.error(&error_name, &error_message)
}

/// Runs the blocking object-path dispatcher until the service requests shutdown.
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
        let reply = process_message(&service, &message);
        connection.send(reply).map_err(|_| {
            ControlError::Dbus(dbus::Error::new_failed("failed to send control reply"))
        })?;
        if service.shutdown().requested() {
            return Ok(());
        }
    }
}

pub fn call_control(member: &str) -> Result<Message, ControlError> {
    call_control_on_bus(SERVICE_NAME, OBJECT_PATH, INTERFACE, member, &[] as &[u8])
}

pub fn call_control_on_bus<A>(
    destination: &str,
    path: &str,
    interface: &str,
    member: &str,
    args: &[A],
) -> Result<Message, ControlError>
where
    A: dbus::arg::RefArg,
{
    let connection = Connection::new_session()?;
    let message = control_request_message(destination, path, interface, member, args)?;
    connection
        .send_with_reply_and_block(message, std::time::Duration::from_secs(5))
        .map_err(Into::into)
}

fn control_request_message<A>(
    destination: &str,
    path: &str,
    interface: &str,
    member: &str,
    args: &[A],
) -> Result<Message, ControlError>
where
    A: dbus::arg::RefArg,
{
    let mut message = Message::new_method_call(destination, path, interface, member)
        .map_err(|error| ControlError::Dbus(dbus::Error::new_failed(&error)))?;
    message.set_auto_start(false);
    message = message.append_ref(args);
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::Rect;
    use crate::platforms::linux::autostart::{Autostart, AutostartError};
    use crate::system::{
        CurrentWindow, MoveTarget, SystemError, WorkAreaCandidate, WorkAreaSnapshot, WorkAreaSource,
    };
    use dbus::ffidisp::RequestNameReply;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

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
        fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError> {
            Err(SystemError::WindowSystem("unexpected Trigger".into()))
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
            _window: usize,
            _target: MoveTarget,
        ) -> Result<(), SystemError> {
            Err(SystemError::WindowSystem("unexpected move".into()))
        }
    }

    #[test]
    fn control_members_map_to_the_shared_service() {
        let service = ApplicationService::new(NoopWindowSystem, NoopAutostart);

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
            request_from_member("EnableAutostart").expect("enable request"),
            Request::Autostart(AutostartRequest::On)
        );
        assert_eq!(
            request_from_member("DisableAutostart").expect("disable request"),
            Request::Autostart(AutostartRequest::Off)
        );
        assert_eq!(
            request_from_member("AutostartStatus").expect("autostart status request"),
            Request::Autostart(AutostartRequest::Status)
        );
        assert_eq!(
            request_from_member("Quit").expect("quit request"),
            Request::Quit
        );
        assert!(matches!(
            request_from_member("Center"),
            Err(ControlError::InvalidRequest)
        ));
        assert!(is_control_member("Status"));
        assert!(!is_control_member("Center"));
        service
            .request(request_from_member("Pause").expect("pause request"))
            .expect("pause succeeds");
        assert_eq!(service.state(), RunState::Paused);
    }

    #[test]
    fn a_successful_quit_reply_uses_the_service_shutdown_effect() {
        let service = ApplicationService::new(NoopWindowSystem, NoopAutostart);
        let mut call = Message::new_method_call(SERVICE_NAME, OBJECT_PATH, INTERFACE, "Quit")
            .expect("valid method call");
        call.set_serial(9);

        let reply = process_message(&service, &call);

        assert_eq!(reply.msg_type(), MessageType::MethodReturn);
        assert!(service.shutdown().requested());
    }

    #[test]
    fn status_state_is_rendered_with_the_fixed_public_vocabulary() {
        assert_eq!(run_state_label(RunState::Active), "active");
        assert_eq!(run_state_label(RunState::Paused), "paused");
    }

    #[test]
    fn control_calls_never_allow_the_bus_to_start_an_instance() {
        let message =
            control_request_message(SERVICE_NAME, OBJECT_PATH, INTERFACE, "Status", &[] as &[u8])
                .expect("valid control request");

        assert!(!message.get_auto_start());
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

    #[test]
    fn autostart_status_round_trips_the_actual_boolean() {
        let mut call =
            Message::new_method_call(SERVICE_NAME, OBJECT_PATH, INTERFACE, "AutostartStatus")
                .expect("valid method call");
        call.set_serial(8);

        let reply = render_response(&call, Response::Autostart(true));

        assert_eq!(reply.get1::<bool>(), Some(true));
    }

    #[test]
    fn unknown_member_is_rendered_as_a_dbus_unknown_method_error() {
        let mut call = Message::new_method_call(SERVICE_NAME, OBJECT_PATH, INTERFACE, "Center")
            .expect("valid method call");
        call.set_serial(11);
        let service = ApplicationService::new(NoopWindowSystem, NoopAutostart);

        let reply = process_message(&service, &call);

        assert_eq!(reply.msg_type(), MessageType::Error);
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
    fn serve_rejects_unknown_member_without_stopping_and_still_serves_status() {
        let bus = PrivateBus::start();
        let service = Arc::new(ApplicationService::new(NoopWindowSystem, NoopAutostart));
        let serve_service = Arc::clone(&service);
        let serve_bus = bus.address.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let connection =
                FfiConnection::open_private(&serve_bus).expect("server connects to private bus");
            connection
                .register()
                .expect("server registers on private bus");
            assert_eq!(
                connection
                    .register_name(SERVICE_NAME, 4)
                    .expect("request private bus name"),
                RequestNameReply::PrimaryOwner
            );
            let result = serve(&connection, serve_service);
            done_tx.send(result).expect("signal serve completion");
        });

        let client =
            FfiConnection::open_private(&bus.address).expect("client connects to private bus");
        client.register().expect("client registers on private bus");
        wait_until_service_ready(&client);

        let unknown = Message::call_with_args(SERVICE_NAME, OBJECT_PATH, INTERFACE, "Center", ());
        let error = client
            .send_with_reply_and_block(unknown, 2000)
            .expect_err("unknown member must return a D-Bus error");
        assert_eq!(
            error.name(),
            Some("org.freedesktop.DBus.Error.UnknownMethod")
        );
        assert!(
            done_rx.try_recv().is_err(),
            "unknown member must not terminate serve"
        );

        let status = Message::new_method_call(SERVICE_NAME, OBJECT_PATH, INTERFACE, "Status")
            .expect("valid status call");
        let status = client
            .send_with_reply_and_block(status, 2000)
            .expect("server remains healthy after unknown member");
        let (state, autostart) = status.get2::<&str, bool>();
        assert_eq!(state, Some("active"));
        assert_eq!(autostart, Some(false));

        let quit = Message::new_method_call(SERVICE_NAME, OBJECT_PATH, INTERFACE, "Quit")
            .expect("valid quit call");
        client
            .send_with_reply_and_block(quit, 2000)
            .expect("quit returns normally");
        assert!(
            done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("serve exits after quit")
                .is_ok()
        );
        server.join().expect("server thread exits cleanly");
    }

    fn wait_until_service_ready(client: &FfiConnection) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            let name_has_owner = Message::call_with_args(
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "NameHasOwner",
                (SERVICE_NAME,),
            );
            let reply = client
                .send_with_reply_and_block(name_has_owner, 1000)
                .expect("query private bus name owner");
            if reply.get1::<bool>() == Some(true) {
                let status =
                    Message::new_method_call(SERVICE_NAME, OBJECT_PATH, INTERFACE, "Status")
                        .expect("valid readiness call");
                if client.send_with_reply_and_block(status, 1000).is_ok() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("control service did not become ready");
    }

    struct PrivateBus {
        child: std::process::Child,
        address: String,
    }

    impl PrivateBus {
        fn start() -> Self {
            let mut child = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("start private dbus-daemon");
            let address = BufReader::new(child.stdout.take().expect("dbus-daemon stdout"))
                .lines()
                .next()
                .expect("dbus-daemon prints an address")
                .expect("dbus-daemon address is UTF-8");
            Self { child, address }
        }
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
