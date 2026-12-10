//! Real-binary checks for the session-owned control surface.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use dbus::blocking::{BlockingSender as _, Connection};
use dbus::message::Message;
use wcenter::control::{INTERFACE, OBJECT_PATH, SERVICE_NAME};
use x11rb::COPY_DEPTH_FROM_PARENT;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass,
};

const WAIT: Duration = Duration::from_secs(5);
static SERIAL: OnceLock<std::sync::Mutex<()>> = OnceLock::new();

struct ChildGuard {
    child: Child,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child }
    }

    fn wait(&mut self) -> std::process::ExitStatus {
        self.child.wait().expect("wait for wcenter")
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

struct TestSession {
    bus: Child,
    bus_address: String,
    xvfb: Child,
    display: String,
    stderr_path: PathBuf,
    state_home: PathBuf,
    config_home: PathBuf,
    x11: x11rb::rust_connection::RustConnection,
    watcher_thread: Option<std::thread::JoinHandle<()>>,
    registrations_path: PathBuf,
}

impl TestSession {
    fn start() -> Self {
        let mut bus = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start private D-Bus");
        let bus_address = BufReader::new(bus.stdout.take().expect("D-Bus stdout"))
            .lines()
            .next()
            .expect("D-Bus address")
            .expect("D-Bus address is UTF-8");

        let mut xvfb = Command::new("Xvfb")
            .args([
                "-displayfd",
                "1",
                "-screen",
                "0",
                "1280x1024x24",
                "-nolisten",
                "tcp",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start private Xvfb");
        let display_number = BufReader::new(xvfb.stdout.take().expect("Xvfb stdout"))
            .lines()
            .next()
            .expect("Xvfb display number")
            .expect("Xvfb display number is UTF-8");
        let display = format!(":{display_number}");
        let stderr_path = std::env::temp_dir().join(format!(
            "wcenter-test-stderr-{}-{}",
            std::process::id(),
            display_number
        ));
        let state_home = std::env::temp_dir().join(format!(
            "wcenter-test-state-{}-{}",
            std::process::id(),
            display_number
        ));
        let config_home = std::env::temp_dir().join(format!(
            "wcenter-test-config-{}-{}",
            std::process::id(),
            display_number
        ));
        std::fs::create_dir_all(&state_home).expect("create test state directory");
        std::fs::create_dir_all(&config_home).expect("create test config directory");

        let x11 = x11rb::connect(Some(&display)).expect("connect test X11").0;
        let session = Self {
            bus,
            bus_address,
            xvfb,
            display,
            stderr_path,
            state_home,
            config_home,
            x11,
            watcher_thread: None,
            registrations_path: std::env::temp_dir().join(format!(
                "wcenter-registrations-{}-{}",
                std::process::id(),
                display_number
            )),
        };
        session.set_root_properties();
        std::thread::sleep(Duration::from_millis(100));
        session
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_wcenter"));
        command
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus_address)
            .env("DISPLAY", &self.display)
            .env("GDK_BACKEND", "x11")
            .env("XDG_STATE_HOME", &self.state_home)
            .env("XDG_CONFIG_HOME", &self.config_home)
            .env("HOME", self.config_home.join("home"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command()
            .args(arguments)
            .output()
            .expect("run wcenter")
    }

    fn managed_autostart_path(&self) -> PathBuf {
        self.config_home.join("autostart/wcenter.desktop")
    }

    fn spawn_start(&self) -> ChildGuard {
        let stderr = std::fs::File::create(&self.stderr_path).expect("create fixture stderr");
        ChildGuard::new(
            self.command()
                .stderr(Stdio::from(stderr))
                .spawn()
                .expect("spawn wcenter"),
        )
    }

    fn with_status_notifier_host(mut self) -> Self {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let address = self.bus_address.clone();
        let registrations_path = self.registrations_path.clone();
        let thread = std::thread::spawn(move || {
            let connection = dbus::ffidisp::Connection::open_private(&address)
                .expect("watcher opens private bus");
            connection.register().expect("watcher registers");
            assert_eq!(
                connection
                    .register_name("org.kde.StatusNotifierWatcher", 4)
                    .expect("watcher requests name"),
                dbus::ffidisp::RequestNameReply::PrimaryOwner
            );
            connection
                .register_object_path("/StatusNotifierWatcher")
                .expect("watcher object path");
            ready_tx.send(()).expect("watcher ready");
            for item in connection.iter(100) {
                let dbus::ffidisp::ConnectionItem::MethodCall(message) = item else {
                    continue;
                };
                let reply = match message.member().as_deref() {
                    Some("Get") => {
                        let (_, property) = message.get2::<String, String>();
                        match property.as_deref() {
                            Some("IsStatusNotifierHostRegistered") => {
                                message.method_return().append1(dbus::arg::Variant(true))
                            }
                            _ => message
                                .method_return()
                                .append1(dbus::arg::Variant(Vec::<String>::new())),
                        }
                    }
                    Some("RegisterStatusNotifierItem") => {
                        let item = message.get1::<String>().unwrap_or_default();
                        let mut file = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&registrations_path)
                            .expect("open registration log");
                        use std::io::Write;
                        writeln!(file, "{item}").expect("record registration");
                        message.method_return()
                    }
                    Some("RegisterStatusNotifierHost") => message.method_return(),
                    _ => message.method_return(),
                };
                connection.send(reply).expect("send watcher reply");
            }
        });
        ready_rx.recv_timeout(WAIT).expect("watcher ready");
        self.watcher_thread = Some(thread);
        self
    }

    fn read_registrations(&self) -> Vec<String> {
        std::fs::read_to_string(&self.registrations_path)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn spawn_start_without_home(&self) -> ChildGuard {
        let stderr = std::fs::File::create(&self.stderr_path).expect("create fixture stderr");
        ChildGuard::new(
            self.command()
                .env_remove("HOME")
                .env_remove("XDG_CONFIG_HOME")
                .stderr(Stdio::from(stderr))
                .spawn()
                .expect("spawn wcenter without HOME"),
        )
    }

    fn wait_for_control(&self) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if !self.name_is_owned() {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            let output = self.run(&["status"]);
            if output.status.success() {
                return;
            }
            if std::fs::read_to_string(&self.stderr_path)
                .is_ok_and(|stderr| !stderr.trim().is_empty())
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "wcenter control surface did not become ready:\n{}",
            std::fs::read_to_string(&self.stderr_path).unwrap_or_default()
        );
    }

    fn wait_for_stderr_requires(&self, expected: &str) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if std::fs::read_to_string(&self.stderr_path)
                .is_ok_and(|stderr| stderr.contains(expected))
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "wcenter did not log {expected:?}:\n{}",
            std::fs::read_to_string(&self.stderr_path).unwrap_or_default()
        );
    }

    fn name_is_owned(&self) -> bool {
        self.name_owned(SERVICE_NAME)
    }

    fn name_owned(&self, name: &str) -> bool {
        let connection = Connection::new_address(&self.bus_address).expect("connect test client");
        let message = Message::new_method_call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
        )
        .expect("build NameHasOwner")
        .append1(name);
        connection
            .send_with_reply_and_block(message, Duration::from_secs(1))
            .ok()
            .and_then(|reply| reply.get1::<bool>())
            == Some(true)
    }

    fn set_root_properties(&self) {
        let root = self.x11.setup().roots[0].root;
        let atom = |name: &str| {
            self.x11
                .intern_atom(false, name.as_bytes())
                .expect("intern atom")
                .reply()
                .expect("intern atom reply")
                .atom
        };
        let active = atom("_NET_ACTIVE_WINDOW");
        let workarea = atom("_NET_WORKAREA");
        let move_resize = atom("_NET_MOVERESIZE_WINDOW");
        self.set_atom_list(atom("_NET_SUPPORTED"), &[active, workarea, move_resize]);
        self.set_u32(active, AtomEnum::WINDOW.into(), &[0]);
        self.set_u32(workarea, AtomEnum::CARDINAL.into(), &[0, 0, 1280, 1024]);

        let window = self.x11.generate_id().expect("generate fixture window");
        self.x11
            .create_window(
                COPY_DEPTH_FROM_PARENT,
                window,
                root,
                100,
                100,
                400,
                300,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .background_pixel(0xffffff)
                    .event_mask(EventMask::STRUCTURE_NOTIFY),
            )
            .expect("create fixture window")
            .check()
            .expect("fixture window accepted");
        self.x11
            .map_window(window)
            .expect("map fixture window")
            .check()
            .expect("fixture window mapped");
        self.x11.flush().expect("flush fixture state");
    }

    fn set_atom_list(&self, property: u32, values: &[u32]) {
        let root = self.x11.setup().roots[0].root;
        let data = values
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect::<Vec<_>>();
        self.x11
            .change_property(
                PropMode::REPLACE,
                root,
                property,
                AtomEnum::ATOM,
                32,
                values.len() as u32,
                &data,
            )
            .expect("set atom list")
            .check()
            .expect("atom list accepted");
    }

    fn set_u32(&self, property: u32, type_: u32, values: &[u32]) {
        let root = self.x11.setup().roots[0].root;
        let data = values
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect::<Vec<_>>();
        self.x11
            .change_property(
                PropMode::REPLACE,
                root,
                property,
                type_,
                32,
                values.len() as u32,
                &data,
            )
            .expect("set property")
            .check()
            .expect("property accepted");
    }

    fn assert_trigger_is_available(&self) {
        let root = self.x11.setup().roots[0].root;
        let keycode = trigger_keycode(&self.x11);

        for modifiers in [
            x11rb::protocol::xproto::ModMask::CONTROL | x11rb::protocol::xproto::ModMask::M1,
            x11rb::protocol::xproto::ModMask::CONTROL
                | x11rb::protocol::xproto::ModMask::M1
                | x11rb::protocol::xproto::ModMask::LOCK,
            x11rb::protocol::xproto::ModMask::CONTROL
                | x11rb::protocol::xproto::ModMask::M1
                | x11rb::protocol::xproto::ModMask::M2,
            x11rb::protocol::xproto::ModMask::CONTROL
                | x11rb::protocol::xproto::ModMask::M1
                | x11rb::protocol::xproto::ModMask::LOCK
                | x11rb::protocol::xproto::ModMask::M2,
        ] {
            let cookie = self
                .x11
                .grab_key(
                    true,
                    root,
                    modifiers,
                    keycode,
                    x11rb::protocol::xproto::GrabMode::ASYNC,
                    x11rb::protocol::xproto::GrabMode::ASYNC,
                )
                .expect("request trigger grab");
            cookie
                .check()
                .expect("trigger grab must be available after Quit");
            self.x11
                .ungrab_key(keycode, root, modifiers)
                .expect("release probe grab")
                .check()
                .expect("probe grab released");
        }
    }

    fn assert_trigger_is_held(&self) {
        let root = self.x11.setup().roots[0].root;
        let keycode = trigger_keycode(&self.x11);
        let modifiers =
            x11rb::protocol::xproto::ModMask::CONTROL | x11rb::protocol::xproto::ModMask::M1;
        let error = self
            .x11
            .grab_key(
                true,
                root,
                modifiers,
                keycode,
                x11rb::protocol::xproto::GrabMode::ASYNC,
                x11rb::protocol::xproto::GrabMode::ASYNC,
            )
            .expect("request competing trigger grab")
            .check()
            .expect_err("running wcenter must retain the Trigger grab");
        assert!(
            matches!(
                error,
                x11rb::errors::ReplyError::X11Error(ref details)
                    if details.error_kind == x11rb::protocol::ErrorKind::Access
            ),
            "expected BadAccess while Trigger is held, got {error:?}"
        );
    }

    fn output_text(output: &Output) -> String {
        format!(
            "stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }
}

impl Drop for TestSession {
    fn drop(&mut self) {
        let _ = self.bus.kill();
        let _ = self.bus.wait();
        if let Some(thread) = self.watcher_thread.take() {
            let _ = thread.join();
        }
        let _ = self.xvfb.kill();
        let _ = self.xvfb.wait();
        let _ = std::fs::remove_dir_all(&self.state_home);
        let _ = std::fs::remove_dir_all(&self.config_home);
        remove_file_if_exists(&self.registrations_path);
        remove_file_if_exists(&self.stderr_path);
    }
}

fn trigger_keycode(connection: &x11rb::rust_connection::RustConnection) -> u8 {
    let min = connection.setup().min_keycode;
    let count = connection
        .setup()
        .max_keycode
        .saturating_sub(min)
        .saturating_add(1);
    let mapping = connection
        .get_keyboard_mapping(min, count)
        .expect("read keyboard mapping")
        .reply()
        .expect("keyboard mapping reply");
    mapping
        .keysyms
        .chunks_exact(usize::from(mapping.keysyms_per_keycode))
        .position(|keysyms| {
            keysyms.contains(&u32::from(b'c')) || keysyms.contains(&u32::from(b'C'))
        })
        .map(|index| min + index as u8)
        .expect("find C keycode")
}

fn remove_file_if_exists(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        panic!("remove fixture file {}: {error}", path.display());
    }
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "command failed: {}\n{}",
        output.status,
        TestSession::output_text(output)
    );
}

fn assert_running_status(output: &Output, expected: &str) {
    assert_success(output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("running ({expected})\ntrigger: Ctrl+Alt+C\nautostart: off\n")
    );
}

#[test]
fn real_binary_duplicate_start_pause_resume_and_quit_preserve_singleton_ownership() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();
    let first = session.spawn_start();
    session.wait_for_control();

    let duplicate = session.run(&[]);
    assert_success(&duplicate);
    assert_eq!(
        String::from_utf8_lossy(&duplicate.stdout),
        "wcenter is already running\n"
    );
    assert!(
        duplicate.stderr.is_empty(),
        "duplicate startup must not touch X11: {}",
        TestSession::output_text(&duplicate)
    );
    let duplicate_without_x11 = session
        .command()
        .env("DISPLAY", "invalid-display-for-singleton-check")
        .output()
        .expect("run duplicate without valid X11");
    assert_success(&duplicate_without_x11);
    assert_eq!(
        String::from_utf8_lossy(&duplicate_without_x11.stdout),
        "wcenter is already running\n"
    );

    assert_running_status(&session.run(&["status"]), "active");
    assert_success(&session.run(&["pause"]));
    session.assert_trigger_is_held();
    assert_success(&session.run(&["pause"]));
    session.assert_trigger_is_held();
    assert_running_status(&session.run(&["status"]), "paused");
    assert_success(&session.run(&["resume"]));
    session.assert_trigger_is_held();
    assert_success(&session.run(&["resume"]));
    session.assert_trigger_is_held();
    assert_running_status(&session.run(&["status"]), "active");
    assert_success(&session.run(&["quit"]));

    let mut first = first;
    assert!(first.wait().success());
    let no_instance = session.run(&["status"]);
    assert_eq!(no_instance.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&no_instance.stderr).contains("org.wcenter.Wcenter"),
        "missing-instance failure should name the unavailable service: {}",
        TestSession::output_text(&no_instance)
    );
    session.assert_trigger_is_available();

    let restarted = session.spawn_start();
    session.wait_for_control();
    assert_running_status(&session.run(&["status"]), "active");
    assert_success(&session.run(&["quit"]));
    let mut restarted = restarted;
    assert!(restarted.wait().success());
}

#[test]
fn real_binary_controls_without_an_instance_fail_without_starting_core() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();

    for command in ["pause", "resume", "status", "quit"] {
        let output = session.run(&[command]);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{command} must fail without an instance: {}",
            TestSession::output_text(&output)
        );
    }

    assert!(!session.name_is_owned());
}

#[test]
fn missing_tray_host_warns_and_leaves_control_available() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();
    let resident = session.spawn_start();

    session.wait_for_stderr_requires(
        "warning: StatusNotifier host is unavailable; continuing without tray",
    );
    session.wait_for_control();
    assert_running_status(&session.run(&["status"]), "active");
    assert_success(&session.run(&["pause"]));
    assert_success(&session.run(&["quit"]));

    let mut resident = resident;
    assert!(resident.wait().success());
}

#[test]
fn tray_registers_with_a_status_notifier_host() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start().with_status_notifier_host();
    let resident = session.spawn_start();
    session.wait_for_control();

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && std::fs::read_to_string(&session.registrations_path).is_err()
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    let registrations = session.read_registrations();
    assert!(
        registrations
            .iter()
            .any(|item| item.starts_with("/org/ayatana")),
        "tray did not register a StatusNotifierItem: {registrations:?}\n{}",
        std::fs::read_to_string(&session.stderr_path).unwrap_or_default()
    );
    assert_success(&session.run(&["quit"]));
    let mut resident = resident;
    assert!(resident.wait().success());
}

#[test]
fn tray_initial_label_reads_managed_autostart_state() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();
    let resident = session.spawn_start();
    session.wait_for_control();
    std::fs::create_dir_all(
        session
            .managed_autostart_path()
            .parent()
            .expect("autostart path has parent"),
    )
    .expect("create managed autostart directory");
    std::fs::write(
        session.managed_autostart_path(),
        "[Desktop Entry]\nType=Application\nName=wcenter\nExec=\"/bin/true\"\nX-Wcenter-Managed=true\n",
    )
    .expect("write managed autostart fixture");
    let status = session.run(&["status"]);
    assert_success(&status);
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("autostart: on\n"),
        "status did not read managed state: {}",
        TestSession::output_text(&status)
    );
    let paused = session.run(&["pause"]);
    assert_success(&paused);
    let status = session.run(&["status"]);
    assert_success(&status);
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("running (paused)\n"),
        "pause control did not reach the service: {}",
        TestSession::output_text(&status)
    );
    assert_success(&session.run(&["quit"]));

    let mut resident = resident;
    assert!(resident.wait().success());
}

#[test]
fn real_binary_autostart_uses_xdg_path_and_refuses_unmanaged_file() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();
    let entry = session.config_home.join("autostart/wcenter.desktop");
    let first = session.spawn_start();
    session.wait_for_control();

    let status = session.run(&["autostart", "status"]);
    assert_success(&status);
    assert_eq!(String::from_utf8_lossy(&status.stdout), "autostart: off\n");
    assert!(!entry.exists(), "first run must not create autostart");

    let enable = session.run(&["autostart", "on"]);
    assert_success(&enable);
    assert_eq!(String::from_utf8_lossy(&enable.stdout), "autostart: on\n");
    let enabled = std::fs::read_to_string(&entry).expect("read enabled entry");
    assert!(enabled.contains("X-Wcenter-Managed=true"));
    assert!(enabled.contains("Exec="));

    let disable = session.run(&["autostart", "off"]);
    assert_success(&disable);
    assert_eq!(String::from_utf8_lossy(&disable.stdout), "autostart: off\n");
    assert!(!entry.exists());

    let unrelated = "[Desktop Entry]\nType=Application\nName=unrelated\nExec=/usr/bin/true\n";
    std::fs::create_dir_all(entry.parent().expect("entry has parent"))
        .expect("create autostart directory");
    std::fs::write(&entry, unrelated).expect("write unrelated entry");
    let refused = session.run(&["autostart", "on"]);
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(
        std::fs::read_to_string(&entry).expect("unrelated entry remains"),
        unrelated
    );

    assert_success(&session.run(&["quit"]));
    let mut first = first;
    assert!(first.wait().success());
}

#[test]
fn real_binary_autostart_reports_missing_home_without_touching_files() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();
    let first = session.spawn_start_without_home();
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && !session.name_is_owned() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        session.name_is_owned(),
        "core should acquire its singleton name"
    );

    let status = session.run(&["autostart", "status"]);
    assert_eq!(status.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&status.stderr).contains("HOME"),
        "missing HOME should be explicit: {}",
        TestSession::output_text(&status)
    );
    let enable = session.run(&["autostart", "on"]);
    assert_eq!(enable.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&enable.stderr).contains("HOME"),
        "missing HOME should be explicit: {}",
        TestSession::output_text(&enable)
    );
    assert!(!session.config_home.join("autostart").exists());

    assert_success(&session.run(&["quit"]));
    let mut first = first;
    assert!(first.wait().success());
}

#[test]
fn controls_are_sent_without_auto_start_permission() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();
    let observer = MessageObserver::start(&session.bus_address);
    let output = session.run(&["status"]);
    assert_eq!(output.status.code(), Some(1));

    let observed = observer.next_request();
    assert!(!observed.get_auto_start());
    assert_eq!(observed.member().as_deref(), Some("Status"));
}

#[test]
fn service_identity_is_stable() {
    assert_eq!(SERVICE_NAME, "org.wcenter.Wcenter");
    assert_eq!(OBJECT_PATH, "/org/wcenter/Wcenter");
    assert_eq!(INTERFACE, "org.wcenter.Control1");
}

struct MessageObserver {
    received: std::sync::mpsc::Receiver<Message>,
    done: std::sync::mpsc::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl MessageObserver {
    fn start(address: &str) -> Self {
        let (received_tx, received) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let address = address.to_string();
        let thread = std::thread::spawn(move || {
            let connection = dbus::ffidisp::Connection::open_private(&address)
                .expect("observer connects to private bus");
            connection.register().expect("observer registers");
            assert_eq!(
                connection
                    .register_name(SERVICE_NAME, 4)
                    .expect("observer owns test service name"),
                dbus::ffidisp::RequestNameReply::PrimaryOwner
            );
            loop {
                let Some(message) = connection.incoming(5000).next() else {
                    return;
                };
                if message.msg_type() == dbus::message::MessageType::MethodCall {
                    let reply = message.method_return();
                    let _ = connection.send(reply);
                    received_tx.send(message).expect("send observed message");
                    break;
                }
            }
            let _ = done_rx.recv_timeout(WAIT);
        });
        Self {
            received,
            done: done_tx,
            thread: Some(thread),
        }
    }

    fn next_request(&self) -> Message {
        self.received
            .recv_timeout(WAIT)
            .expect("observe rendered control request")
    }
}

impl Drop for MessageObserver {
    fn drop(&mut self) {
        let _ = self.done.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
