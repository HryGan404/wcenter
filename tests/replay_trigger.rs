#![cfg(target_os = "linux")]

//! Real-binary checks for the settled Trigger replay behavior.

use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dbus::blocking::{BlockingSender as _, Connection as DbusConnection};
use dbus::message::Message;
use wcenter::control::SERVICE_NAME;
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConfigureWindowAux,
    ConnectionExt as _, EventMask, InputFocus, MapState, PropMode, Window,
};
use x11rb::wrapper::ConnectionExt as _;

const WAIT: Duration = Duration::from_secs(5);
const TARGET_NAME: &str = "wcenter replay target";
static SERIAL: OnceLock<std::sync::Mutex<()>> = OnceLock::new();

struct ChildGuard {
    child: Child,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child }
    }

    fn wait(mut self) -> std::process::ExitStatus {
        self.child.wait().expect("wait for child")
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MoveRequest {
    window: Window,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

struct MinimalWindowManager {
    stop: Arc<AtomicBool>,
    moves: Receiver<MoveRequest>,
    thread: Option<JoinHandle<()>>,
}

impl MinimalWindowManager {
    fn start(display: &str, target: Window, move_atom: Atom) -> Self {
        let (moves_tx, moves) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let display = display.to_owned();
        let thread = std::thread::spawn(move || {
            let (connection, screen_number) =
                x11rb::connect(Some(&display)).expect("minimal WM connects to Xvfb");
            let root = connection.setup().roots[screen_number].root;
            connection
                .change_window_attributes(
                    root,
                    &ChangeWindowAttributesAux::new().event_mask(
                        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                    ),
                )
                .expect("select WM root events")
                .check()
                .expect("WM root events accepted");
            while !thread_stop.load(Ordering::Relaxed) {
                while let Some(event) = connection.poll_for_event().expect("poll WM X11 events") {
                    let Event::ClientMessage(event) = event else {
                        continue;
                    };
                    if event.type_ != move_atom {
                        continue;
                    }
                    let values = client_message_u32s(&event);
                    let [flags, x, y, width, height, ..] = values.as_slice() else {
                        continue;
                    };
                    if flags & 0x0f00 != 0x0f00 || *width == 0 || *height == 0 {
                        continue;
                    }
                    let request = MoveRequest {
                        window: event.window,
                        x: *x as i32,
                        y: *y as i32,
                        width: *width,
                        height: *height,
                    };
                    connection
                        .configure_window(
                            target,
                            &ConfigureWindowAux::new()
                                .x(request.x)
                                .y(request.y)
                                .width(request.width)
                                .height(request.height),
                        )
                        .expect("minimal WM requests move")
                        .check()
                        .expect("minimal WM move accepted");
                    connection.flush().expect("flush minimal WM move");
                    moves_tx.send(request).expect("record minimal WM move");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        Self {
            stop,
            moves,
            thread: Some(thread),
        }
    }

    fn next_move(&self) -> MoveRequest {
        self.moves
            .recv_timeout(WAIT)
            .expect("daemon sends a move action")
    }

    fn assert_no_extra_move(&self) {
        match self.moves.recv_timeout(Duration::from_millis(250)) {
            Err(RecvTimeoutError::Timeout) => {}
            other => panic!("expected no additional move, got {other:?}"),
        }
    }
}

impl Drop for MinimalWindowManager {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct ReplaySession {
    bus: Child,
    bus_address: String,
    xvfb: Child,
    xev: ChildGuard,
    display: String,
    stderr_path: PathBuf,
    state_home: PathBuf,
    target_log_path: PathBuf,
    log_path: PathBuf,
    target: Window,
    x11: x11rb::rust_connection::RustConnection,
    move_atom: Atom,
}

impl ReplaySession {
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

        let unique = format!("{}-{display_number}", std::process::id());
        let run_dir = std::env::temp_dir().join(format!("wcenter-replay-{unique}"));
        fs::create_dir_all(&run_dir).expect("create replay run directory");
        let stderr_path = run_dir.join("wcenter.stderr");
        let state_home = run_dir.join("state");
        let target_log_path = run_dir.join("target.log");
        let log_path = state_home.join("wcenter/wcenter.log");
        fs::create_dir_all(&state_home).expect("create replay state directory");

        let target_file = File::create(&target_log_path).expect("create target log");
        let xev = Command::new("xev")
            .args([
                "-name",
                TARGET_NAME,
                "-geometry",
                "500x300+100+100",
                "-event",
                "keyboard",
            ])
            .env("DISPLAY", &display)
            .stdin(Stdio::null())
            .stdout(Stdio::from(target_file))
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn independent replay target");

        let (x11, _) = x11rb::connect(Some(&display)).expect("connect replay supervisor");
        let root = x11.setup().roots[0].root;
        let target = wait_for_named_window(&x11, root, TARGET_NAME);
        let move_atom = intern(&x11, "_NET_MOVERESIZE_WINDOW");
        let session = Self {
            bus,
            bus_address,
            xvfb,
            xev: ChildGuard::new(xev),
            display,
            stderr_path,
            state_home,
            target_log_path,
            log_path,
            target,
            x11,
            move_atom,
        };
        session.configure_target();
        session
    }

    fn configure_target(&self) {
        let root = self.x11.setup().roots[0].root;
        set_atom_list(
            &self.x11,
            root,
            intern(&self.x11, "_NET_SUPPORTED"),
            &[
                intern(&self.x11, "_NET_ACTIVE_WINDOW"),
                intern(&self.x11, "_NET_WORKAREA"),
                self.move_atom,
            ],
        );
        set_u32(
            &self.x11,
            root,
            intern(&self.x11, "_NET_ACTIVE_WINDOW"),
            AtomEnum::WINDOW.into(),
            &[self.target],
        );
        set_u32(
            &self.x11,
            root,
            intern(&self.x11, "_NET_CLIENT_LIST"),
            AtomEnum::WINDOW.into(),
            &[self.target],
        );
        set_u32(
            &self.x11,
            root,
            intern(&self.x11, "_NET_CURRENT_DESKTOP"),
            AtomEnum::CARDINAL.into(),
            &[0],
        );
        set_u32(
            &self.x11,
            root,
            intern(&self.x11, "_NET_NUMBER_OF_DESKTOPS"),
            AtomEnum::CARDINAL.into(),
            &[1],
        );
        set_u32(
            &self.x11,
            root,
            intern(&self.x11, "_NET_WORKAREA"),
            AtomEnum::CARDINAL.into(),
            &[0, 0, 1280, 1024],
        );
        set_atom_list(
            &self.x11,
            self.target,
            intern(&self.x11, "_NET_WM_WINDOW_TYPE"),
            &[intern(&self.x11, "_NET_WM_WINDOW_TYPE_NORMAL")],
        );
        set_atom_list(
            &self.x11,
            self.target,
            intern(&self.x11, "_NET_WM_ALLOWED_ACTIONS"),
            &[intern(&self.x11, "_NET_WM_ACTION_MOVE")],
        );
        self.x11
            .set_input_focus(InputFocus::PARENT, self.target, x11rb::CURRENT_TIME)
            .expect("focus replay target")
            .check()
            .expect("replay target focused");
        self.x11.flush().expect("flush replay target setup");
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            let viewable = self
                .x11
                .get_window_attributes(self.target)
                .expect("read target attributes")
                .reply()
                .expect("target attribute reply")
                .map_state
                == MapState::VIEWABLE;
            if viewable {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("independent replay target did not become viewable");
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_wcenter"));
        command
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus_address)
            .env("DISPLAY", &self.display)
            .env("XDG_STATE_HOME", &self.state_home)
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

    fn spawn_start(&self) -> ChildGuard {
        let stderr = File::create(&self.stderr_path).expect("create daemon stderr");
        ChildGuard::new(
            self.command()
                .stderr(Stdio::from(stderr))
                .spawn()
                .expect("spawn wcenter"),
        )
    }

    fn spawn_start_with_stderr(&self, stderr: Stdio) -> ChildGuard {
        ChildGuard::new(
            self.command()
                .stderr(stderr)
                .spawn()
                .expect("spawn wcenter"),
        )
    }

    fn wait_for_control(&self) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if self.name_is_owned() && self.run(&["status"]).status.success() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "wcenter control surface did not become ready:\n{}",
            fs::read_to_string(&self.stderr_path).unwrap_or_default()
        );
    }

    fn name_is_owned(&self) -> bool {
        let connection =
            DbusConnection::new_address(&self.bus_address).expect("connect test client");
        let message = Message::new_method_call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
        )
        .expect("build NameHasOwner")
        .append1(SERVICE_NAME);
        connection
            .send_with_reply_and_block(message, Duration::from_secs(1))
            .ok()
            .and_then(|reply| reply.get1::<bool>())
            == Some(true)
    }

    fn inject_trigger(&self) {
        let output = Command::new("xdotool")
            .args([
                "keydown", "ctrl", "keydown", "alt", "key", "c", "keyup", "alt", "keyup", "ctrl",
            ])
            .env("DISPLAY", &self.display)
            .output()
            .expect("run xdotool");
        assert!(
            output.status.success(),
            "xdotool failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn inject_trigger_fully_released(&self) {
        self.inject_trigger();
        self.x11.flush().expect("flush injected Trigger");
    }

    fn list_held_trigger_keys(&self) -> Vec<u8> {
        let keys = self
            .x11
            .query_keymap()
            .expect("query replay keymap")
            .reply()
            .expect("replay keymap reply")
            .keys;
        [
            keycode_for_modifier(&self.x11, "Control_L"),
            keycode_for_modifier(&self.x11, "Alt_L"),
            keycode_for_keysym(&self.x11, b'c'),
        ]
        .into_iter()
        .filter(|keycode| {
            keys[usize::from(*keycode) / 8] & (1u8 << (usize::from(*keycode) % 8)) != 0
        })
        .collect()
    }

    fn assert_no_trigger_keys_held(&self) -> usize {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if self.list_held_trigger_keys().is_empty() {
                return 0;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("injected Trigger modifiers or key remained held");
    }

    fn target_key_press_count(&self) -> usize {
        self.target_key_event_count("KeyPress")
    }

    fn target_key_release_count(&self) -> usize {
        self.target_key_event_count("KeyRelease")
    }

    fn target_key_event_count(&self, event_name: &str) -> usize {
        fs::read_to_string(&self.target_log_path)
            .expect("read independent target log")
            .lines()
            .filter(|line| line.starts_with(event_name))
            .filter(|line| line.contains("keysym 0x63, c"))
            .count()
    }

    fn daemon_action_count(&self) -> usize {
        let current = fs::read_to_string(&self.log_path).unwrap_or_default();
        let older = fs::read_to_string(self.log_path.with_extension("log.1")).unwrap_or_default();
        current
            .lines()
            .chain(older.lines())
            .filter(|line| line.contains("] trigger window="))
            .count()
    }

    fn diagnostics(&self) -> String {
        fs::read_to_string(&self.log_path).expect("read bounded diagnostics")
    }
}

fn spawn_release_daemon(binary: &std::path::Path, session: &ReplaySession) -> ChildGuard {
    let stderr = File::create(&session.stderr_path).expect("create release stderr");
    let mut command = Command::new(binary);
    command
        .env("DBUS_SESSION_BUS_ADDRESS", &session.bus_address)
        .env("DISPLAY", &session.display)
        .env("XDG_STATE_HOME", &session.state_home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(stderr));
    ChildGuard::new(command.spawn().expect("spawn release wcenter"))
}

impl Drop for ReplaySession {
    fn drop(&mut self) {
        let _ = self.xev.child.kill();
        let _ = self.xvfb.kill();
        let _ = self.xvfb.wait();
        let _ = self.bus.kill();
        let _ = self.bus.wait();
        let _ = fs::remove_dir_all(self.stderr_path.parent().expect("run directory"));
    }
}

fn intern(connection: &x11rb::rust_connection::RustConnection, name: &str) -> Atom {
    connection
        .intern_atom(false, name.as_bytes())
        .expect("intern atom")
        .reply()
        .expect("intern atom reply")
        .atom
}

fn set_atom_list(
    connection: &x11rb::rust_connection::RustConnection,
    window: Window,
    property: Atom,
    values: &[Atom],
) {
    set_property32(connection, window, property, AtomEnum::ATOM.into(), values);
}

fn set_u32(
    connection: &x11rb::rust_connection::RustConnection,
    window: Window,
    property: Atom,
    type_: Atom,
    values: &[u32],
) {
    set_property32(connection, window, property, type_, values);
}

fn set_property32(
    connection: &x11rb::rust_connection::RustConnection,
    window: Window,
    property: Atom,
    type_: Atom,
    values: &[u32],
) {
    let data = values
        .iter()
        .flat_map(|value| value.to_ne_bytes())
        .collect::<Vec<_>>();
    connection
        .change_property(
            PropMode::REPLACE,
            window,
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

fn keycode_for_keysym(connection: &x11rb::rust_connection::RustConnection, keysym: u8) -> u8 {
    let setup = connection.setup();
    let count = setup
        .max_keycode
        .saturating_sub(setup.min_keycode)
        .saturating_add(1);
    let mapping = connection
        .get_keyboard_mapping(setup.min_keycode, count)
        .expect("read replay keyboard mapping")
        .reply()
        .expect("replay keyboard mapping reply");
    mapping
        .keysyms
        .chunks_exact(usize::from(mapping.keysyms_per_keycode))
        .position(|keysyms| keysyms.contains(&u32::from(keysym)))
        .map(|index| setup.min_keycode + index as u8)
        .expect("find replay keysym")
}

fn keycode_for_modifier(connection: &x11rb::rust_connection::RustConnection, name: &str) -> u8 {
    let keysym = match name {
        "Control_L" => 0xffe3,
        "Alt_L" => 0xffe9,
        _ => panic!("unknown replay modifier {name}"),
    };
    let setup = connection.setup();
    let count = setup
        .max_keycode
        .saturating_sub(setup.min_keycode)
        .saturating_add(1);
    let mapping = connection
        .get_keyboard_mapping(setup.min_keycode, count)
        .expect("read replay modifier mapping")
        .reply()
        .expect("replay modifier mapping reply");
    mapping
        .keysyms
        .chunks_exact(usize::from(mapping.keysyms_per_keycode))
        .position(|keysyms| keysyms.contains(&keysym))
        .map(|index| setup.min_keycode + index as u8)
        .expect("find replay modifier")
}

fn client_message_u32s(event: &ClientMessageEvent) -> Vec<u32> {
    event
        .data
        .as_data32()
        .iter()
        .flat_map(|value| value.to_ne_bytes())
        .collect::<Vec<_>>()
        .chunks_exact(4)
        .map(|chunk| u32::from_ne_bytes(chunk.try_into().expect("four-byte chunk")))
        .collect()
}

fn wait_for_named_window(
    connection: &x11rb::rust_connection::RustConnection,
    root: Window,
    name: &str,
) -> Window {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        let children = connection
            .query_tree(root)
            .expect("query replay X tree")
            .reply()
            .expect("replay X tree reply")
            .children;
        for child in children {
            let reply = connection
                .get_property(false, child, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 1024)
                .expect("read replay window name")
                .reply()
                .expect("replay window name reply");
            if reply.value.eq_ignore_ascii_case(name.as_bytes()) {
                return child;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("independent replay target window did not appear");
}

#[test]
fn two_process_probe_rejects_replay_and_forwards_no_trigger_key() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let wm = MinimalWindowManager::start(&session.display, session.target, session.move_atom);
    let daemon = session.spawn_start();
    session.wait_for_control();

    session.inject_trigger();
    let first_move = wm.next_move();
    assert_eq!(
        first_move,
        MoveRequest {
            window: session.target,
            x: 390,
            y: 362,
            width: 500,
            height: 300,
        }
    );
    assert_eq!(session.target_key_press_count(), 0);
    assert_eq!(session.daemon_action_count(), 1);
    let diagnostics = session.diagnostics();
    assert!(diagnostics.contains("trigger Ctrl+Alt+C registered"));
    let expected_trigger = format!(
        "trigger window={} original=(102, 102, 500, 300) target=(390, 362, 500, 300)",
        session.target
    );
    assert!(diagnostics.contains(&expected_trigger));
    assert!(!diagnostics.contains(TARGET_NAME));
    for line in diagnostics.lines() {
        assert!(
            line.starts_with('[') && line.as_bytes().get(20) == Some(&b']'),
            "diagnostic has no local timestamp: {line}"
        );
    }
    let stderr = fs::read_to_string(&session.stderr_path).expect("read daemon stderr");
    assert!(
        stderr.lines().any(|line| line.contains(&expected_trigger)),
        "stderr did not contain the timestamped Trigger record:\n{stderr}"
    );
    assert_eq!(session.target_key_release_count(), 0);
    assert_eq!(session.assert_no_trigger_keys_held(), 0);

    assert!(session.run(&["quit"]).status.success());
    assert!(daemon.wait().success());
}

#[test]
fn real_trigger_centers_weixin_kde_override_window_without_resizing() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let root = session.x11.setup().roots[0].root;
    session
        .x11
        .change_property8(
            PropMode::REPLACE,
            session.target,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"wechat\0Wechat\0",
        )
        .expect("set Weixin WM_CLASS")
        .check()
        .expect("Weixin WM_CLASS accepted");
    set_atom_list(
        &session.x11,
        session.target,
        intern(&session.x11, "_NET_WM_WINDOW_TYPE"),
        &[
            intern(&session.x11, "_KDE_NET_WM_WINDOW_TYPE_OVERRIDE"),
            intern(&session.x11, "_NET_WM_WINDOW_TYPE_NORMAL"),
        ],
    );
    set_u32(
        &session.x11,
        session.target,
        intern(&session.x11, "_NET_WM_ALLOWED_ACTIONS"),
        AtomEnum::ATOM.into(),
        &[intern(&session.x11, "_NET_WM_ACTION_MOVE")],
    );
    set_u32(
        &session.x11,
        session.target,
        intern(&session.x11, "_NET_WM_STATE"),
        AtomEnum::ATOM.into(),
        &[],
    );
    set_u32(
        &session.x11,
        root,
        intern(&session.x11, "_NET_ACTIVE_WINDOW"),
        AtomEnum::WINDOW.into(),
        &[session.target],
    );
    set_u32(
        &session.x11,
        root,
        intern(&session.x11, "_NET_CLIENT_LIST"),
        AtomEnum::WINDOW.into(),
        &[session.target],
    );
    session.x11.sync().expect("publish Weixin Trigger fixture");
    let size_before = session
        .x11
        .get_geometry(session.target)
        .expect("read Weixin size before Trigger")
        .reply()
        .expect("Weixin size reply before Trigger");

    let wm = MinimalWindowManager::start(&session.display, session.target, session.move_atom);
    let daemon = session.spawn_start();
    session.wait_for_control();
    session.inject_trigger_fully_released();

    assert_eq!(
        wm.next_move(),
        MoveRequest {
            window: session.target,
            x: 390,
            y: 362,
            width: 500,
            height: 300,
        }
    );
    let size_after = session
        .x11
        .get_geometry(session.target)
        .expect("read Weixin size after Trigger")
        .reply()
        .expect("Weixin size reply after Trigger");
    assert_eq!(
        (size_after.width, size_after.height),
        (size_before.width, size_before.height)
    );
    assert_eq!(
        session
            .x11
            .get_window_attributes(session.target)
            .expect("read mapped Weixin state")
            .reply()
            .expect("mapped Weixin state reply")
            .map_state,
        MapState::VIEWABLE
    );
    assert!(session.run(&["quit"]).status.success());
    assert!(daemon.wait().success());
}

#[test]
fn paused_trigger_forwards_no_key_and_never_centers() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let wm = MinimalWindowManager::start(&session.display, session.target, session.move_atom);
    let daemon = session.spawn_start();
    session.wait_for_control();
    assert!(session.run(&["pause"]).status.success());

    session.inject_trigger_fully_released();
    wm.assert_no_extra_move();
    assert_eq!(session.target_key_press_count(), 0);
    assert_eq!(session.target_key_release_count(), 0);
    assert_eq!(session.daemon_action_count(), 0);
    assert_eq!(session.assert_no_trigger_keys_held(), 0);

    assert!(session.run(&["quit"]).status.success());
    assert!(daemon.wait().success());
}

#[test]
fn full_stderr_does_not_prevent_logging_or_centering() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let wm = MinimalWindowManager::start(&session.display, session.target, session.move_atom);
    let daemon = session.spawn_start_with_stderr(Stdio::from(
        File::options()
            .write(true)
            .open("/dev/full")
            .expect("open full stderr sink"),
    ));
    session.wait_for_control();

    session.inject_trigger();
    let move_request = wm.next_move();
    assert_eq!(
        move_request,
        MoveRequest {
            window: session.target,
            x: 390,
            y: 362,
            width: 500,
            height: 300,
        }
    );
    let diagnostics = session.diagnostics();
    let expected_trigger = format!(
        "trigger window={} original=(102, 102, 500, 300) target=(390, 362, 500, 300)",
        session.target
    );
    assert!(diagnostics.contains(&expected_trigger));

    assert!(session.run(&["quit"]).status.success());
    assert!(daemon.wait().success());
}

#[test]
fn full_stderr_smoke_uses_the_release_binary() {
    let binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/wcenter");
    if !binary.is_file() {
        eprintln!("SKIP: release binary unavailable at {}", binary.display());
        return;
    }
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let wm = MinimalWindowManager::start(&session.display, session.target, session.move_atom);
    let mut command = Command::new(&binary);
    command
        .env("DBUS_SESSION_BUS_ADDRESS", &session.bus_address)
        .env("DISPLAY", &session.display)
        .env("XDG_STATE_HOME", &session.state_home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(
            File::options()
                .write(true)
                .open("/dev/full")
                .expect("open full stderr sink"),
        ));
    let daemon = ChildGuard::new(command.spawn().expect("spawn release wcenter"));
    session.wait_for_control();

    session.inject_trigger();
    assert_eq!(
        wm.next_move(),
        MoveRequest {
            window: session.target,
            x: 390,
            y: 362,
            width: 500,
            height: 300,
        }
    );

    let mut quit = Command::new(&binary);
    quit.env("DBUS_SESSION_BUS_ADDRESS", &session.bus_address)
        .env("DISPLAY", &session.display)
        .env("XDG_STATE_HOME", &session.state_home)
        .arg("quit");
    assert!(
        quit.output()
            .expect("quit release wcenter")
            .status
            .success()
    );
    assert!(daemon.wait().success());
}

#[test]
fn limited_file_size_rotation_preserves_existing_diagnostics() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let wm = MinimalWindowManager::start(&session.display, session.target, session.move_atom);
    let log_dir = session.state_home.join("wcenter");
    fs::create_dir_all(&log_dir).expect("create diagnostics directory");
    let log_path = log_dir.join("wcenter.log");
    let old_path = log_dir.join("wcenter.log.1");
    let newest_tail = b"newest-current-tail\n";
    let mut current = vec![b'o'; 1_100_000];
    current[1_100_000 - newest_tail.len()..].copy_from_slice(newest_tail);
    fs::write(&log_path, current).expect("write oversized current log");
    fs::write(&old_path, b"older-sentinel\n").expect("write older sentinel");
    fs::write(log_dir.join("wcenter.log.2"), b"extra archive").expect("write extra archive");

    let mut command = session.command();
    command.stderr(Stdio::from(
        File::create(&session.stderr_path).expect("create daemon stderr"),
    ));
    // SAFETY: the child-only hook calls async-signal-safe setrlimit and
    // constructs no Rust runtime state before returning.
    unsafe {
        command.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: 600 * 1024,
                rlim_max: 600 * 1024,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        });
    }
    let daemon = ChildGuard::new(command.spawn().expect("spawn size-limited wcenter"));
    session.wait_for_control();
    session.inject_trigger_fully_released();
    assert_eq!(session.assert_no_trigger_keys_held(), 0);
    assert_eq!(
        wm.next_move(),
        MoveRequest {
            window: session.target,
            x: 390,
            y: 362,
            width: 500,
            height: 300,
        }
    );
    assert!(session.run(&["pause"]).status.success());
    assert!(session.run(&["resume"]).status.success());
    let quit = session.run(&["quit"]);
    assert!(
        quit.status.success(),
        "quit failed: {}",
        String::from_utf8_lossy(&quit.stderr)
    );
    assert!(daemon.wait().success());

    let current = fs::read(&log_path).expect("current diagnostics remain");
    let old = fs::read(&old_path).expect("older diagnostics remain");
    assert!(
        current.len() as u64 <= 1_048_576,
        "current was {} bytes",
        current.len()
    );
    assert!(old.len() as u64 <= 1_048_576);
    assert!(old.ends_with(newest_tail));
    assert!(!log_dir.join("wcenter.log.2").exists());
}

#[test]
fn stderr_diagnostics_share_the_file_timestamp_and_record() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let daemon = session.spawn_start();
    session.wait_for_control();
    assert!(session.run(&["pause"]).status.success());
    assert!(session.run(&["resume"]).status.success());
    assert!(session.run(&["quit"]).status.success());
    assert!(daemon.wait().success());

    let file = fs::read_to_string(&session.log_path).expect("read diagnostics file");
    let stderr = fs::read_to_string(&session.stderr_path).expect("read diagnostics stderr");
    let file_records: Vec<_> = file
        .lines()
        .filter(|line| line.ends_with(" paused") || line.ends_with(" resumed"))
        .collect();
    let stderr_records: Vec<_> = stderr
        .lines()
        .filter(|line| line.ends_with(" paused") || line.ends_with(" resumed"))
        .collect();
    assert_eq!(stderr_records, file_records);
    assert!(
        file_records
            .iter()
            .all(|record| { record.starts_with('[') && record.as_bytes().get(20) == Some(&b']') })
    );
}

#[test]
fn release_fifo_log_path_does_not_block_startup_or_centering() {
    let binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/wcenter");
    if !binary.is_file() {
        return;
    }
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let wm = MinimalWindowManager::start(&session.display, session.target, session.move_atom);
    let log_dir = session.state_home.join("wcenter");
    fs::create_dir_all(&log_dir).expect("create diagnostics directory");
    let c_path =
        std::ffi::CString::new(session.log_path.as_os_str().as_bytes()).expect("FIFO path");
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let daemon = spawn_release_daemon(&binary, &session);
    session.wait_for_control();
    session.inject_trigger_fully_released();
    assert_eq!(
        wm.next_move(),
        MoveRequest {
            window: session.target,
            x: 390,
            y: 362,
            width: 500,
            height: 300,
        }
    );
    assert!(session.run(&["quit"]).status.success());
    assert!(daemon.wait().success());
    let stderr = fs::read_to_string(&session.stderr_path).expect("read stderr diagnostics");
    let errors = stderr
        .lines()
        .filter(|line| line.contains("log error: failed to write diagnostics to"))
        .collect::<Vec<_>>();
    assert!(
        !errors.is_empty(),
        "logging failure must reach stderr:\n{stderr}"
    );
    assert!(
        errors[0].contains(session.log_path.to_str().expect("UTF-8 log path"))
            && errors[0].contains("not a regular file owned by this user"),
        "logging failure lost its path or I/O cause: {}",
        errors[0]
    );
}

#[test]
fn release_symlink_log_path_leaves_target_untouched() {
    use std::os::unix::fs::symlink;

    let binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/wcenter");
    if !binary.is_file() {
        return;
    }
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let log_dir = session.state_home.join("wcenter");
    fs::create_dir_all(&log_dir).expect("create diagnostics directory");
    let target = log_dir.join("target");
    fs::write(&target, b"sentinel").expect("write symlink target");
    symlink(&target, &session.log_path).expect("create log symlink");
    let daemon = spawn_release_daemon(&binary, &session);
    session.wait_for_control();
    assert_eq!(fs::read(&target).expect("read target"), b"sentinel");
    assert!(session.run(&["quit"]).status.success());
    assert!(daemon.wait().success());
}

#[test]
fn release_symlink_log_directory_is_not_followed() {
    use std::os::unix::fs::symlink;

    let binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/wcenter");
    if !binary.is_file() {
        return;
    }
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let target = session.state_home.join("outside");
    fs::create_dir_all(&target).expect("create symlink target directory");
    symlink(&target, session.state_home.join("wcenter")).expect("link diagnostic directory");
    let daemon = spawn_release_daemon(&binary, &session);
    session.wait_for_control();
    assert!(
        !target.join("wcenter.log").exists(),
        "logging must not follow a parent-directory symlink"
    );
    assert!(session.run(&["quit"]).status.success());
    assert!(daemon.wait().success());
}

#[test]
fn release_fifo_lock_path_does_not_block_logging() {
    let binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/wcenter");
    if !binary.is_file() {
        return;
    }
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let log_dir = session.state_home.join("wcenter");
    fs::create_dir_all(&log_dir).expect("create diagnostics directory");
    let lock_path = log_dir.join("wcenter.log.lock");
    let c_path = std::ffi::CString::new(lock_path.as_os_str().as_bytes()).expect("lock FIFO path");
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let daemon = spawn_release_daemon(&binary, &session);
    session.wait_for_control();
    assert!(session.run(&["quit"]).status.success());
    assert!(daemon.wait().success());
}

#[test]
fn x11_disconnect_is_diagnosed_once_and_exits_with_failure() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let mut session = ReplaySession::start();
    let binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/wcenter");
    if !binary.is_file() {
        return;
    }
    let daemon = spawn_release_daemon(&binary, &session);
    session.wait_for_control();

    session.xvfb.kill().expect("terminate X server");
    session.xvfb.wait().expect("wait for X server");
    let status = daemon.wait();

    assert!(!status.success(), "lost X11 must be a process failure");
    let file = fs::read_to_string(&session.log_path).expect("read diagnostics");
    let stderr = fs::read_to_string(&session.stderr_path).expect("read stderr");
    for output in [&file, &stderr] {
        let matches = output
            .lines()
            .filter(|line| line.contains("X11 event loop failed:"))
            .collect::<Vec<_>>();
        assert_eq!(matches.len(), 1, "runtime failure must be logged once");
        assert!(
            matches[0].contains("X11 connection failed:")
                && matches[0].contains("The X11 server closed the connection"),
            "runtime failure must retain the concrete X11 error: {}",
            matches[0]
        );
    }
}

#[test]
fn dbus_disconnect_is_diagnosed_and_exits_with_failure() {
    use std::time::Duration;

    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let mut session = ReplaySession::start();
    let binary = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/wcenter");
    if !binary.is_file() {
        return;
    }
    let mut daemon = spawn_release_daemon(&binary, &session);
    session.wait_for_control();

    session.bus.kill().expect("terminate D-Bus");
    session.bus.wait().expect("wait for D-Bus");
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = daemon.child.try_wait().expect("poll daemon") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "daemon did not exit after D-Bus disconnect"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(!status.success());

    let file = fs::read_to_string(&session.log_path).expect("read diagnostics");
    let stderr = fs::read_to_string(&session.stderr_path).expect("read stderr");
    for output in [&file, &stderr] {
        let matches = output
            .lines()
            .filter(|line| line.contains("D-Bus event loop failed:"))
            .collect::<Vec<_>>();
        assert_eq!(matches.len(), 1, "runtime failure must be logged once");
        assert!(
            matches[0].contains("D-Bus session connection was disconnected"),
            "runtime failure must retain the concrete D-Bus error: {}",
            matches[0]
        );
    }
}

#[test]
fn repeated_triggers_center_once_per_press_without_feedback_or_stuck_keys() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let wm = MinimalWindowManager::start(&session.display, session.target, session.move_atom);
    let daemon = session.spawn_start();
    session.wait_for_control();

    for _ in 0..3 {
        session.inject_trigger_fully_released();
    }
    for _ in 0..3 {
        assert_eq!(
            wm.next_move(),
            MoveRequest {
                window: session.target,
                x: 390,
                y: 362,
                width: 500,
                height: 300,
            }
        );
    }
    wm.assert_no_extra_move();
    assert_eq!(session.daemon_action_count(), 3);
    assert_eq!(session.target_key_press_count(), 0);
    assert_eq!(session.target_key_release_count(), 0);
    assert_eq!(session.assert_no_trigger_keys_held(), 0);

    assert!(session.run(&["quit"]).status.success());
    assert!(daemon.wait().success());
}

#[test]
fn trigger_allows_events_while_paused() {
    let _serial = SERIAL
        .get_or_init(Default::default)
        .lock()
        .expect("serial replay test lock");
    let session = ReplaySession::start();
    let wm = MinimalWindowManager::start(&session.display, session.target, session.move_atom);
    let daemon = session.spawn_start();
    session.wait_for_control();
    assert!(session.run(&["pause"]).status.success());

    session.inject_trigger_fully_released();
    wm.assert_no_extra_move();
    assert_eq!(session.daemon_action_count(), 0);
    assert_eq!(session.assert_no_trigger_keys_held(), 0);

    assert!(session.run(&["quit"]).status.success());
    assert!(daemon.wait().success());
}
