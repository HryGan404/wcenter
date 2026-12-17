#![cfg(target_os = "linux")]

//! Process-level checks for the public Autostart control surface.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use dbus::ffidisp::{Connection as FfiConnection, RequestNameReply};
use wcenter::application::{ApplicationService, Rect};
use wcenter::platforms::linux::autostart::XdgAutostart;
use wcenter::platforms::linux::control::{self, serve};
use wcenter::system::{
    CurrentWindow, MoveTarget, SystemError, WindowSystem, WorkAreaCandidate, WorkAreaSnapshot,
    WorkAreaSource,
};

struct NoopWindowSystem;

static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

impl WindowSystem for NoopWindowSystem {
    fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError> {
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
        _window: usize,
        _target: MoveTarget,
    ) -> Result<(), SystemError> {
        Ok(())
    }
}

struct TestContext {
    directory: PathBuf,
    state_home: PathBuf,
    bus_address: String,
    bus: Child,
}

impl TestContext {
    fn start() -> Self {
        let test_id = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
        let directory =
            std::env::temp_dir().join(format!("wcenter-cli-test-{}-{test_id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("create test directory");
        let state_home = directory.join("state");
        std::fs::create_dir_all(&state_home).expect("create test state directory");

        let mut bus = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start private dbus-daemon");
        let bus_address = BufReader::new(bus.stdout.take().expect("dbus stdout"))
            .lines()
            .next()
            .expect("dbus-daemon prints its address")
            .expect("dbus-daemon address is UTF-8");
        Self {
            directory,
            state_home,
            bus_address,
            bus,
        }
    }

    fn entry(&self) -> PathBuf {
        self.directory.join("autostart/wcenter.desktop")
    }

    fn executable(&self) -> PathBuf {
        self.directory.join("wcenter-current")
    }

    fn log_path(&self) -> PathBuf {
        self.state_home.join("wcenter/wcenter.log")
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_wcenter"));
        command
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus_address)
            .env("XDG_CONFIG_HOME", &self.directory)
            .env("XDG_STATE_HOME", &self.state_home)
            .env("HOME", self.directory.join("home"));
        command
    }

    fn run(&self, arguments: &[&str]) -> std::process::Output {
        self.command()
            .args(arguments)
            .output()
            .expect("run wcenter control command")
    }
}

impl Drop for TestContext {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
        let _ = self.bus.kill();
        let _ = self.bus.wait();
    }
}

fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("make executable");
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn decode_desktop_exec(contents: &str) -> Option<String> {
    let raw = contents
        .lines()
        .find_map(|line| line.strip_prefix("Exec="))?;
    let mut decoded = String::new();
    let mut characters = raw.chars();
    while let Some(character) = characters.next() {
        if character == '\\' {
            decoded.push(match characters.next()? {
                '\\' => '\\',
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                's' => ' ',
                _ => return None,
            });
        } else {
            decoded.push(character);
        }
    }
    let value = decoded.strip_prefix('"')?.strip_suffix('"')?;
    let mut executable = String::new();
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character == '\\' {
            executable.push(characters.next()?);
        } else {
            executable.push(character);
        }
    }
    Some(executable)
}

fn start_service(context: &TestContext) -> std::thread::JoinHandle<()> {
    let executable = context.executable();
    std::fs::write(&executable, "").expect("write executable placeholder");
    make_executable(&executable);
    let autostart = XdgAutostart::from_parts(context.entry(), executable);
    let service = Arc::new(ApplicationService::new(NoopWindowSystem, autostart));
    let bus_address = context.bus_address.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let connection =
            FfiConnection::open_private(&bus_address).expect("server connects to private bus");
        connection
            .register()
            .expect("server registers on private bus");
        assert_eq!(
            connection
                .register_name(control::SERVICE_NAME, 4)
                .expect("server owns private bus name"),
            RequestNameReply::PrimaryOwner
        );
        ready_tx.send(()).expect("signal server readiness");
        serve(&connection, service).expect("serve controls until quit");
    });
    ready_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("server becomes ready");
    server
}

#[test]
fn autostart_cli_controls_actual_managed_file_state() {
    let context = TestContext::start();
    let server = start_service(&context);

    let before = context.run(&["autostart", "status"]);
    assert!(before.status.success());
    assert_eq!(String::from_utf8_lossy(&before.stdout), "autostart: off\n");
    assert!(!context.entry().exists(), "first run creates no entry");

    let enable = context.run(&["autostart", "on"]);
    assert!(enable.status.success());
    assert_eq!(String::from_utf8_lossy(&enable.stdout), "autostart: on\n");
    let contents = std::fs::read_to_string(context.entry()).expect("read enabled entry");
    assert!(contents.lines().any(|line| line == "Name=Wcenter"));
    assert!(contents.contains("X-Wcenter-Managed=true"));
    assert_eq!(
        decode_desktop_exec(&contents).as_deref(),
        std::fs::canonicalize(context.executable())
            .expect("canonicalize current executable")
            .to_str()
    );
    if let Ok(validation) = Command::new("desktop-file-validate")
        .arg(context.entry())
        .output()
    {
        assert!(
            validation.status.success(),
            "desktop-file-validate rejected enabled entry:\n{}",
            String::from_utf8_lossy(&validation.stderr)
        );
    }

    let after = context.run(&["autostart", "status"]);
    assert!(after.status.success());
    assert_eq!(String::from_utf8_lossy(&after.stdout), "autostart: on\n");

    let unrelated = "[Desktop Entry]\nType=Application\nExec=/usr/bin/unrelated\n".to_string();
    std::fs::write(context.entry(), &unrelated).expect("write unrelated entry");
    let refused = context.run(&["autostart", "off"]);
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(
        std::fs::read_to_string(context.entry()).expect("unrelated entry remains"),
        unrelated
    );

    std::fs::write(
        context.entry(),
        "[Desktop Entry]\nType=Application\nName=wcenter\nExec=\"/old/wcenter\"\nX-Wcenter-Managed=true\n",
    )
    .expect("write managed entry");
    let disable = context.run(&["autostart", "off"]);
    assert!(disable.status.success());
    assert_eq!(String::from_utf8_lossy(&disable.stdout), "autostart: off\n");
    assert!(!context.entry().exists(), "managed entry is removed");

    let quit = context.run(&["quit"]);
    assert!(quit.status.success());
    server.join().expect("server exits after quit");
}

#[test]
fn failed_control_request_logs_only_inside_isolated_state_home() {
    let context = TestContext::start();
    let server = start_service(&context);
    let caller_home = context.directory.join("caller-home");
    std::fs::create_dir_all(&caller_home).expect("create simulated caller home");
    let unrelated = "[Desktop Entry]\nType=Application\nExec=/usr/bin/unrelated\n";
    std::fs::create_dir_all(
        context
            .entry()
            .parent()
            .expect("autostart entry has parent"),
    )
    .expect("create autostart directory");
    std::fs::write(context.entry(), unrelated).expect("write unrelated entry");

    let refused = context
        .command()
        .env("HOME", &caller_home)
        .args(["autostart", "off"])
        .output()
        .expect("run failing control command");

    assert_eq!(refused.status.code(), Some(1));
    assert!(
        !caller_home
            .join(".local/state/wcenter/wcenter.log")
            .exists(),
        "test diagnostics must not use the caller's HOME"
    );
    let diagnostics = std::fs::read_to_string(context.log_path())
        .expect("failing control request writes isolated diagnostics");
    assert!(diagnostics.contains("autostart entry already exists and is not managed by wcenter"));
    assert!(
        diagnostics.contains(
            context
                .entry()
                .to_str()
                .expect("test autostart path is UTF-8")
        )
    );

    let quit = context.run(&["quit"]);
    assert!(quit.status.success());
    server.join().expect("server exits after quit");
}
