#![cfg(target_os = "linux")]

//! Real-binary checks for the session-owned control surface.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant};

use dbus::arg::Variant;
use dbus::arg::messageitem::MessageItem;
use dbus::blocking::{BlockingSender as _, Connection};
use dbus::message::Message;
use wcenter::platforms::linux::control::{INTERFACE, OBJECT_PATH, SERVICE_NAME};
use x11rb::COPY_DEPTH_FROM_PARENT;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass,
};

const WAIT: Duration = Duration::from_secs(5);
static SERIAL: OnceLock<std::sync::Mutex<()>> = OnceLock::new();

struct TrayMenuItem {
    id: i32,
    label: String,
    checked: Option<i64>,
}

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
    watcher_stop: Option<mpsc::Sender<()>>,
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
        std::fs::create_dir_all(config_home.join("home")).expect("create test home directory");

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
            watcher_stop: None,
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
            .env("XDG_CACHE_HOME", self.config_home.join("cache"))
            .env("HOME", self.config_home.join("home"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn command_ignoring_fixture_stderr(&self) -> Command {
        let mut command = self.command();
        command.stderr(Stdio::null());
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
        let (stop_tx, stop_rx) = mpsc::channel();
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
            loop {
                if stop_rx.try_recv().is_ok() {
                    return;
                }
                let Some(message) = connection.incoming(100).next() else {
                    continue;
                };
                if message.msg_type() != dbus::MessageType::MethodCall {
                    continue;
                }
                match message.member().as_deref() {
                    Some("Get") => {
                        let (_, property) = message.get2::<String, String>();
                        let value = match property.as_deref() {
                            Some("IsStatusNotifierHostRegistered") => {
                                message.method_return().append1(dbus::arg::Variant(true))
                            }
                            _ => message
                                .method_return()
                                .append1(dbus::arg::Variant(Vec::<String>::new())),
                        };
                        connection.send(value).expect("send watcher property reply");
                    }
                    Some("RegisterStatusNotifierItem") => {
                        let item = message.get1::<String>().unwrap_or_default();
                        let sender = message
                            .sender()
                            .map(|sender| sender.to_string())
                            .unwrap_or_else(|| "<none>".to_owned());
                        let mut file = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&registrations_path)
                            .expect("open registration log");
                        use std::io::Write;
                        writeln!(file, "{sender}\t{item}").expect("record registration");
                        connection
                            .send(message.method_return())
                            .expect("send registration reply");
                    }
                    Some("RegisterStatusNotifierHost") => {
                        connection
                            .send(message.method_return())
                            .expect("send host registration reply");
                    }
                    _ => {
                        connection
                            .send(message.method_return())
                            .expect("send watcher reply");
                    }
                }
            }
        });
        ready_rx.recv_timeout(WAIT).expect("watcher ready");
        self.watcher_thread = Some(thread);
        self.watcher_stop = Some(stop_tx);
        self
    }

    fn stop_status_notifier_host(&mut self) {
        if let Some(stop) = self.watcher_stop.take() {
            stop.send(()).expect("stop StatusNotifier watcher loop");
        }
        if let Some(thread) = self.watcher_thread.take() {
            thread.join().expect("stop StatusNotifier watcher");
        }
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if !self.name_owned("org.kde.StatusNotifierWatcher") {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("StatusNotifier watcher did not release its bus name");
    }

    fn read_registrations(&self) -> Vec<String> {
        std::fs::read_to_string(&self.registrations_path)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn wait_for_tray_registration(&self) -> (String, String) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline && self.read_registrations().is_empty() {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.read_registrations()
            .into_iter()
            .find_map(|line| {
                let (sender, item) = line.split_once('\t')?;
                item.contains("/org/ayatana/NotificationItem/wcenter")
                    .then(|| (sender.to_owned(), item.to_owned()))
            })
            .expect("tray registered its StatusNotifierItem")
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

    fn wait_for_control_without_stderr_file(&self) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if self.name_is_owned()
                && self
                    .command_ignoring_fixture_stderr()
                    .args(["status"])
                    .output()
                    .is_ok_and(|output| output.status.success())
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("wcenter control surface did not become ready");
    }

    fn wait_for_empty_control(&self) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if !self.name_is_owned() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("wcenter service name was still owned before the test");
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

    fn wait_for_exit(&self, resident: &mut ChildGuard) -> std::process::ExitStatus {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if let Some(status) = resident.child.try_wait().expect("poll wcenter exit") {
                return status;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "wcenter did not exit after Quit:\n{}",
            std::fs::read_to_string(&self.stderr_path).unwrap_or_default()
        );
    }

    fn wait_for_name_release(&self) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if !self.name_is_owned() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("wcenter D-Bus name remained owned after Quit");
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

    fn status_state(&self) -> String {
        let output = self.run(&["status"]);
        assert_success(&output);
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .expect("status has a state line")
            .to_owned()
    }

    fn tray_menu_path_for_owner(&self, owner: &str, registration: &str) -> dbus::Path<'static> {
        let path = registration
            .strip_prefix(':')
            .and_then(|rest| rest.split_once('/'))
            .map(|(_, path)| format!("/{path}"))
            .unwrap_or_else(|| registration.to_owned());
        let connection = Connection::new_address(&self.bus_address).expect("connect test client");
        let message =
            Message::new_method_call(owner, path, "org.freedesktop.DBus.Properties", "Get")
                .expect("build StatusNotifierItem Menu property request")
                .append2("org.kde.StatusNotifierItem", "Menu");
        let reply = connection
            .send_with_reply_and_block(message, Duration::from_secs(2))
            .expect("read StatusNotifierItem Menu path");
        let (menu,): (Variant<dbus::Path<'static>>,) = reply
            .read_all()
            .expect("decode StatusNotifierItem Menu path");
        menu.0
    }

    fn tray_menu_items(&self, owner: &str, menu_path: &dbus::Path<'static>) -> Vec<TrayMenuItem> {
        let connection = Connection::new_address(&self.bus_address).expect("connect test client");
        let deadline = Instant::now() + WAIT;
        let reply = loop {
            let message = Message::new_method_call(
                owner,
                menu_path.clone(),
                "com.canonical.dbusmenu",
                "GetLayout",
            )
            .expect("build dbusmenu GetLayout request")
            .append3(0i32, -1i32, Vec::<String>::new());
            match connection.send_with_reply_and_block(message, Duration::from_secs(2)) {
                Ok(reply) => break reply,
                Err(error) if Instant::now() < deadline => {
                    let _ = error;
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => {
                    let introspect = Message::new_method_call(
                        owner,
                        menu_path.clone(),
                        "org.freedesktop.DBus.Introspectable",
                        "Introspect",
                    )
                    .expect("build menu introspection request");
                    let introspect = connection
                        .send_with_reply_and_block(introspect, Duration::from_secs(2))
                        .map(|reply| reply.get1::<String>().unwrap_or_default())
                        .unwrap_or_else(|error| format!("<introspection failed: {error}>"));
                    panic!(
                        "read tray menu layout from {owner} {menu_path}: {error}\nstderr:\n{}\nmenu:\n{}",
                        std::fs::read_to_string(&self.stderr_path).unwrap_or_default(),
                        introspect,
                    )
                }
            }
        };
        let mut args = reply.iter_init();
        let _revision: u32 = args.get().expect("dbusmenu layout revision");
        args.next();
        let layout = args.get::<MessageItem>().expect("dbusmenu layout");
        let MessageItem::Struct(root) = layout else {
            panic!("dbusmenu root layout is not a struct");
        };
        let [
            MessageItem::Int32(_root_id),
            MessageItem::Dict(_),
            MessageItem::Array(children),
        ] = root.as_slice()
        else {
            panic!("unexpected dbusmenu root layout: {root:?}");
        };
        let mut entries = Vec::new();
        for child in children.iter() {
            let MessageItem::Variant(child) = child else {
                panic!("dbusmenu child layout is not a variant: {child:?}");
            };
            let MessageItem::Struct(child) = &**child else {
                panic!("dbusmenu child layout is not a struct: {child:?}");
            };
            let [
                MessageItem::Int32(id),
                MessageItem::Dict(properties),
                MessageItem::Array(_),
            ] = child.as_slice()
            else {
                panic!("unexpected dbusmenu child layout: {child:?}");
            };
            let property = |name: &str| {
                properties
                    .iter()
                    .find_map(|(key, value)| match (key.peel(), value.peel()) {
                        (MessageItem::Str(key), value) if key == name => Some(value),
                        _ => None,
                    })
            };
            let label = property("label")
                .and_then(|value| match value {
                    MessageItem::Str(label) => Some(label.as_str()),
                    _ => None,
                })
                .expect("tray menu item has a label");
            let checked = property("toggle-state").and_then(|value| match value {
                MessageItem::Int32(value) => Some(i64::from(*value)),
                _ => None,
            });
            entries.push(TrayMenuItem {
                id: *id,
                label: label.to_owned(),
                checked,
            });
        }
        entries
    }

    fn menu_items_for_registration(&self, owner: &str, registration: &str) -> Vec<TrayMenuItem> {
        let menu_path = self.tray_menu_path_for_owner(owner, registration);
        self.tray_menu_items(owner, &menu_path)
    }

    fn click_menu_entry(&self, owner: &str, menu_path: &dbus::Path<'static>, id: i32) {
        let connection = Connection::new_address(&self.bus_address).expect("connect test client");
        let message =
            Message::new_method_call(owner, menu_path.clone(), "com.canonical.dbusmenu", "Event")
                .expect("build dbusmenu Event request")
                .append1(id)
                .append1("clicked")
                .append1(Variant(String::new()))
                .append1(0u32);
        connection
            .send_with_reply_and_block(message, Duration::from_secs(2))
            .expect("click tray menu item");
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
        if let Some(stop) = self.watcher_stop.take() {
            let _ = stop.send(());
        }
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
    if let Err(error) = std::fs::remove_file(path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            panic!("remove fixture file {}: {error}", path.display());
        }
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
fn occupied_trigger_reports_shortcut_conflict_and_releases_session_ownership() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();
    let root = session.x11.setup().roots[0].root;
    let keycode = trigger_keycode(&session.x11);
    let modifiers =
        x11rb::protocol::xproto::ModMask::CONTROL | x11rb::protocol::xproto::ModMask::M1;
    session
        .x11
        .grab_key(
            true,
            root,
            modifiers,
            keycode,
            x11rb::protocol::xproto::GrabMode::ASYNC,
            x11rb::protocol::xproto::GrabMode::ASYNC,
        )
        .expect("request occupying Trigger grab")
        .check()
        .expect("occupying Trigger grab is accepted");

    let failed = session.run(&[]);
    assert_eq!(failed.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        stderr.contains("failed to register Ctrl+Alt+C")
            && stderr.contains("the shortcut may already be in use"),
        "occupied Trigger must explain the shortcut conflict: {stderr}"
    );
    session.wait_for_empty_control();
    assert_eq!(session.run(&["status"]).status.code(), Some(1));

    session
        .x11
        .ungrab_key(keycode, root, modifiers)
        .expect("release occupying Trigger grab")
        .check()
        .expect("occupying Trigger grab released");
    let resident = session.spawn_start();
    session.wait_for_control();
    assert_success(&session.run(&["quit"]));
    let mut resident = resident;
    assert!(resident.wait().success());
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
fn tray_advertises_aperture_for_both_gtk_themes() {
    let _serial = SERIAL.get_or_init(Default::default).lock().unwrap();
    for (theme, expected) in [
        ("Adwaita", "wcenter-graphite-symbolic"),
        ("Adwaita:dark", "wcenter-white-symbolic"),
    ] {
        let session = TestSession::start().with_status_notifier_host();
        let mut resident =
            ChildGuard::new(session.command().env("GTK_THEME", theme).spawn().unwrap());
        session.wait_for_control();
        let (owner, path) = session.wait_for_tray_registration();
        let connection = Connection::new_address(&session.bus_address).unwrap();
        let proxy = connection.with_proxy(owner, path, Duration::from_secs(2));
        use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
        let icon: String = proxy.get("org.kde.StatusNotifierItem", "IconName").unwrap();
        assert_eq!(icon, expected, "GTK theme {theme}");
        let dir: String = proxy
            .get("org.kde.StatusNotifierItem", "IconThemePath")
            .unwrap();
        if !dir.is_empty() {
            assert!(Path::new(&dir).join(format!("{icon}.svg")).is_file());
        }
        assert_success(&session.run(&["quit"]));
        assert!(resident.wait().success());
    }
}

#[test]
fn tray_registers_with_a_status_notifier_host() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();
    session.wait_for_empty_control();
    let session = session.with_status_notifier_host();
    let resident = session.spawn_start();
    session.wait_for_control();

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && std::fs::read_to_string(&session.registrations_path).is_err()
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    let registrations = session.read_registrations();
    assert!(
        registrations.iter().any(|line| line
            .split_once('\t')
            .is_some_and(|(_, item)| item.starts_with("/org/ayatana"))),
        "tray did not register a StatusNotifierItem: {registrations:?}\n{}",
        std::fs::read_to_string(&session.stderr_path).unwrap_or_default()
    );
    assert_success(&session.run(&["quit"]));
    let mut resident = resident;
    assert!(resident.wait().success());
}

#[test]
fn tray_quit_exits_cleanly_and_releases_the_session_and_trigger() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();
    session.wait_for_empty_control();
    let session = session.with_status_notifier_host();
    let mut resident = session.spawn_start();
    session.wait_for_control();

    let (owner, registration) = session.wait_for_tray_registration();
    let entries = session.menu_items_for_registration(&owner, &registration);
    assert_eq!(
        entries
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        ["Pause", "Autostart", "Quit"]
    );
    let quit_id = entries
        .iter()
        .find(|item| item.label == "Quit")
        .map(|item| item.id)
        .expect("tray menu has Quit");

    let menu_path = session.tray_menu_path_for_owner(&owner, &registration);
    session.click_menu_entry(&owner, &menu_path, quit_id);

    let status = session.wait_for_exit(&mut resident);
    assert!(
        status.success(),
        "tray Quit must exit cleanly, not panic or abort: {status}\n{}",
        std::fs::read_to_string(&session.stderr_path).unwrap_or_default()
    );
    session.wait_for_name_release();
    session.assert_trigger_is_available();

    let restarted = session.spawn_start();
    session.wait_for_control();
    assert_eq!(session.status_state(), "running (active)");
    assert_success(&session.run(&["quit"]));
    let mut restarted = restarted;
    assert!(restarted.wait().success());
}

#[test]
fn tray_pause_resume_and_autostart_events_delegate_to_the_service() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();
    session.wait_for_empty_control();
    let session = session.with_status_notifier_host();
    let mut resident = session.spawn_start();
    session.wait_for_control();

    let (owner, registration) = session.wait_for_tray_registration();
    let menu_path = session.tray_menu_path_for_owner(&owner, &registration);
    let entries = session.tray_menu_items(&owner, &menu_path);
    let pause_id = entries[0].id;
    let autostart_id = entries[1].id;
    assert_eq!(entries[1].checked, Some(0));

    session.click_menu_entry(&owner, &menu_path, pause_id);
    assert_eq!(session.status_state(), "running (paused)");
    let entries = session.tray_menu_items(&owner, &menu_path);
    assert_eq!(entries[0].label, "Resume");

    session.click_menu_entry(&owner, &menu_path, pause_id);
    assert_eq!(session.status_state(), "running (active)");
    let entries = session.tray_menu_items(&owner, &menu_path);
    assert_eq!(entries[0].label, "Pause");

    session.click_menu_entry(&owner, &menu_path, autostart_id);
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && !session.managed_autostart_path().exists() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        session.managed_autostart_path().exists(),
        "Autostart tray event did not create the managed entry"
    );
    let output = session.run(&["autostart", "status"]);
    assert_success(&output);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "autostart: on\n");
    let entries = session.tray_menu_items(&owner, &menu_path);
    assert_eq!(entries[1].checked, Some(1));

    session.click_menu_entry(&owner, &menu_path, autostart_id);
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && session.managed_autostart_path().exists() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !session.managed_autostart_path().exists(),
        "second Autostart tray event did not remove the managed entry"
    );
    let entries = session.tray_menu_items(&owner, &menu_path);
    assert_eq!(entries[1].checked, Some(0));

    assert_success(&session.run(&["quit"]));
    let status = session.wait_for_exit(&mut resident);
    assert!(status.success(), "wcenter exited with {status}");
}

#[test]
fn tray_is_restored_after_the_status_notifier_host_restarts() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let mut session = TestSession::start();
    session.wait_for_empty_control();
    session = session.with_status_notifier_host();
    let mut resident = session.spawn_start();
    session.wait_for_control();

    session.wait_for_tray_registration();
    for _ in 0..2 {
        session.stop_status_notifier_host();
        std::fs::remove_file(&session.registrations_path)
            .expect("clear previous host registrations");
        assert_success(&session.run(&["pause"]));
        assert_eq!(session.status_state(), "running (paused)");
        session = session.with_status_notifier_host();

        let (owner, registration) = session.wait_for_tray_registration();
        let menu_path = session.tray_menu_path_for_owner(&owner, &registration);
        let entries = session.tray_menu_items(&owner, &menu_path);
        assert_eq!(entries[0].label, "Resume");
        session.click_menu_entry(&owner, &menu_path, entries[0].id);
        assert_eq!(session.status_state(), "running (active)");
    }

    assert_success(&session.run(&["quit"]));
    let status = session.wait_for_exit(&mut resident);
    assert!(status.success(), "wcenter exited with {status}");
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
fn release_environment_without_usable_state_root_does_not_write_in_the_current_directory() {
    let _guard = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial test lock");
    let session = TestSession::start();
    let cwd = session.state_home.join("working-directory");
    std::fs::create_dir_all(&cwd).expect("create isolated working directory");
    let env_cases = [
        ("empty-xdg", "", ""),
        ("missing-home", "", "HOME"),
        ("relative-home", "", "relative"),
        ("relative-xdg", "relative/state", ""),
    ];
    for (label, xdg, home) in env_cases {
        let stderr = session.state_home.join(format!("{label}.stderr"));
        let mut command = session.command();
        command.current_dir(&cwd).env("XDG_STATE_HOME", xdg);
        if home == "HOME" {
            command.env_remove("HOME");
        } else {
            command.env("HOME", home);
        }
        command.stderr(Stdio::from(
            std::fs::File::create(&stderr).expect("create stderr"),
        ));
        let mut daemon = ChildGuard::new(command.spawn().expect("spawn wcenter"));
        session.wait_for_control_without_stderr_file();
        assert!(session.run(&["quit"]).status.success());
        assert!(daemon.wait().success());
        assert!(
            !cwd.join(".local").exists(),
            "{label} must not write under the current directory"
        );
    }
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
