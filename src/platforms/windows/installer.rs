//! Bounded installer handshake with an existing Windows resident process.

use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::platforms::windows::control::{
    ControlClientError, ControlRequest, ControlTransport, InstanceNames, request_until,
};

pub const STOP_TIMEOUT: Duration = Duration::from_secs(10);
pub const POLL_INTERVAL: Duration = Duration::from_millis(50);
pub const HELPER_STOP: &str = "stop-daemon";
pub const HELPER_CLEAN_AUTOSTART: &str = "clean-autostart";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HelperRequest {
    StopDaemon { install_dir: PathBuf },
    CleanAutostart { install_dir: PathBuf },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HelperUsageError {
    MissingAction,
    UnknownAction,
    MissingInstallDir,
    InstallDirNotAbsolute,
    UnexpectedArgument,
}

impl HelperUsageError {
    pub const fn exit_code(self) -> u32 {
        1601
    }
}

pub fn parse_helper_args<I, S>(args: I) -> Result<HelperRequest, HelperUsageError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut args = args.into_iter().map(Into::into).skip(1);
    let Some(action_flag) = args.next() else {
        return Err(HelperUsageError::MissingAction);
    };
    let action = if action_flag == "--action" {
        args.next().ok_or(HelperUsageError::MissingAction)?
    } else {
        action_flag
            .strip_prefix("--action=")
            .ok_or(HelperUsageError::UnknownAction)?
            .to_owned()
    };
    let action = match action.as_str() {
        HELPER_STOP => Ok(HelperAction::Stop),
        HELPER_CLEAN_AUTOSTART => Ok(HelperAction::Clean),
        _ => Err(HelperUsageError::UnknownAction),
    }?;
    let install_dir = match args.next() {
        Some(value) if value.starts_with("--install-dir=") => {
            value["--install-dir=".len()..].to_owned()
        }
        Some(value) if value == "--install-dir" => {
            args.next().ok_or(HelperUsageError::MissingInstallDir)?
        }
        Some(_) => return Err(HelperUsageError::UnexpectedArgument),
        None => return Err(HelperUsageError::MissingInstallDir),
    };
    if args.next().is_some() {
        return Err(HelperUsageError::UnexpectedArgument);
    }
    let install_dir = PathBuf::from(install_dir);
    if !crate::platforms::windows::path::is_absolute(&install_dir) {
        return Err(HelperUsageError::InstallDirNotAbsolute);
    }
    Ok(match action {
        HelperAction::Stop => HelperRequest::StopDaemon { install_dir },
        HelperAction::Clean => HelperRequest::CleanAutostart { install_dir },
    })
}

/// Runs the helper after the MSI has supplied an explicit action and install
/// directory through its custom-action data.
pub fn helper_main_with_args<I, S>(args: I) -> u32
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    match parse_helper_args(args) {
        Ok(HelperRequest::StopDaemon { .. }) => helper_stop_daemon(),
        Ok(HelperRequest::CleanAutostart { install_dir }) => helper_clean_autostart(install_dir),
        Err(error) => {
            eprintln!("invalid Windows installer helper arguments: {error:?}");
            error.exit_code()
        }
    }
}

#[derive(Clone, Copy)]
enum HelperAction {
    Stop,
    Clean,
}

pub trait ResidentProbe {
    /// Returns whether the resident process still owns its user-session instance.
    fn is_running(&self, names: &InstanceNames) -> io::Result<bool>;
}

pub trait Clock {
    fn now(&self) -> Instant;

    fn sleep(&self, duration: Duration);
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum InstallerHandshakeError {
    #[error("cannot determine the wcenter instance to stop: {0}")]
    InstanceIdentity(String),
    #[error("cannot ask the running wcenter daemon to quit: {0}")]
    QuitRequest(String),
    #[error(
        "the running wcenter daemon did not exit within {seconds} seconds; installation aborted"
    )]
    ExitTimeout { seconds: u64 },
    #[error("cannot inspect whether the wcenter daemon exited: {0}")]
    Probe(String),
}

impl InstallerHandshakeError {
    pub fn exit_code(&self) -> u32 {
        match self {
            Self::InstanceIdentity(_) => 1601,
            Self::QuitRequest(_) | Self::ExitTimeout { .. } | Self::Probe(_) => 1603,
        }
    }
}

/// Runs one MSI custom action through the dedicated installer helper.
#[cfg(target_os = "windows")]
fn helper_stop_daemon() -> u32 {
    use crate::platforms::windows::control::{NamedPipeTransport, native_instance_names};

    match native_instance_names() {
        Ok(names) => match stop_existing_resident(
            &NamedPipeTransport::new(),
            &NativeResidentProbe,
            &SystemClock,
            &names,
        ) {
            Ok(_) => 0,
            Err(error) => {
                eprintln!("wcenter installer helper: {error}");
                error.exit_code()
            }
        },
        Err(error) => {
            eprintln!(
                "wcenter installer helper: cannot determine the current user session: {error}"
            );
            1601
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn helper_stop_daemon() -> u32 {
    eprintln!("wcenter installer stop-daemon is only available on Windows");
    1601
}

#[cfg(target_os = "windows")]
fn helper_clean_autostart(install_dir: PathBuf) -> u32 {
    use crate::platforms::windows::autostart::{CurrentUserRun, WindowsAutostart};

    let install_dir = match install_dir.canonicalize() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("cannot resolve the installed wcenter directory: {error}");
            return 1603;
        }
    };
    let executable = install_dir.join("wcenter.exe");
    let autostart = WindowsAutostart::<CurrentUserRun>::new(CurrentUserRun, executable);
    match autostart.remove_managed_value() {
        Ok(outcome) => {
            eprintln!("wcenter installer autostart cleanup: {outcome:?}");
            0
        }
        Err(error) => {
            eprintln!("wcenter installer autostart cleanup failed: {error}");
            1603
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn helper_clean_autostart(_install_dir: PathBuf) -> u32 {
    eprintln!("wcenter installer clean-autostart is only available on Windows");
    1601
}

#[cfg(target_os = "windows")]
struct NativeResidentProbe;

#[cfg(target_os = "windows")]
impl ResidentProbe for NativeResidentProbe {
    fn is_running(&self, names: &InstanceNames) -> io::Result<bool> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

        let name = names
            .singleton
            .encode_utf16()
            .chain([0])
            .collect::<Vec<_>>();
        // SAFETY: the name is NUL-terminated and the returned handle is owned.
        let handle = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
        if !handle.is_null() {
            // SAFETY: OpenMutexW returned a unique handle for this probe.
            unsafe {
                CloseHandle(handle);
            }
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error().map(|code| code as u32) {
            Some(2 | 3 | 123) => Ok(false),
            _ => Err(error),
        }
    }
}

fn stop_existing_resident<T, P, C>(
    transport: &T,
    probe: &P,
    clock: &C,
    names: &InstanceNames,
) -> Result<(), InstallerHandshakeError>
where
    T: ControlTransport,
    P: ResidentProbe,
    C: Clock,
{
    let deadline = clock.now() + STOP_TIMEOUT;
    let mutex_present = probe
        .is_running(names)
        .map_err(|error| InstallerHandshakeError::Probe(error.to_string()))?;
    if !mutex_present {
        return Ok(());
    }

    match request_until(transport, names, ControlRequest::Quit, deadline) {
        Ok(output) if output.is_empty() => {}
        Ok(_) => {
            return Err(InstallerHandshakeError::QuitRequest(
                "control daemon returned an unexpected Quit response".into(),
            ));
        }
        Err(ControlClientError::Transport(io::ErrorKind::TimedOut)) => {
            return Err(InstallerHandshakeError::ExitTimeout {
                seconds: STOP_TIMEOUT.as_secs(),
            });
        }
        Err(ControlClientError::DaemonUnavailable) => {
            return Err(InstallerHandshakeError::QuitRequest(
                "the resident mutex exists but its control pipe is unavailable".into(),
            ));
        }
        Err(error) => {
            return Err(InstallerHandshakeError::QuitRequest(error.to_string()));
        }
    }

    loop {
        let running = probe
            .is_running(names)
            .map_err(|error| InstallerHandshakeError::Probe(error.to_string()))?;
        if !running {
            return Ok(());
        }
        if clock.now() >= deadline {
            return Err(InstallerHandshakeError::ExitTimeout {
                seconds: STOP_TIMEOUT.as_secs(),
            });
        }
        clock.sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(clock.now())));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::io;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use crate::platforms::windows::control::{ControlTransport, InstanceNames};

    use super::{
        HelperRequest, HelperUsageError, InstallerHandshakeError, ResidentProbe, STOP_TIMEOUT,
        parse_helper_args, stop_existing_resident,
    };

    struct FakeTransport(io::Result<Vec<u8>>);

    impl ControlTransport for FakeTransport {
        fn call(
            &self,
            _pipe_name: &str,
            _request: &[u8],
            _deadline: std::time::Instant,
        ) -> io::Result<Vec<u8>> {
            match &self.0 {
                Ok(response) => Ok(response.clone()),
                Err(error) => Err(match error.raw_os_error() {
                    Some(code) => io::Error::from_raw_os_error(code),
                    None => io::Error::new(error.kind(), error.to_string()),
                }),
            }
        }
    }

    struct ScriptedProbe(RefCell<VecDeque<io::Result<bool>>>);

    impl ScriptedProbe {
        fn new(results: impl IntoIterator<Item = io::Result<bool>>) -> Self {
            Self(RefCell::new(results.into_iter().collect()))
        }
    }

    impl ResidentProbe for ScriptedProbe {
        fn is_running(&self, _names: &InstanceNames) -> io::Result<bool> {
            self.0
                .borrow_mut()
                .pop_front()
                .expect("enough scripted mutex probe results")
        }
    }

    struct FakeClock {
        now: RefCell<Instant>,
        sleeps: RefCell<Vec<Duration>>,
    }

    impl FakeClock {
        fn new() -> Self {
            Self {
                now: RefCell::new(Instant::now()),
                sleeps: RefCell::default(),
            }
        }
    }

    impl super::Clock for FakeClock {
        fn now(&self) -> Instant {
            *self.now.borrow()
        }

        fn sleep(&self, duration: Duration) {
            self.sleeps.borrow_mut().push(duration);
            *self.now.borrow_mut() += duration;
        }
    }

    fn names() -> InstanceNames {
        InstanceNames {
            singleton: r"Local\wcenter.test.mutex".into(),
            pipe: r"\\.\pipe\Local\wcenter.test.control".into(),
        }
    }

    #[test]
    fn helper_accepts_explicit_action_and_install_dir() {
        assert_eq!(
            parse_helper_args([
                "wcenter-installer.exe",
                "--action",
                "stop-daemon",
                "--install-dir",
                r"C:\Users\alice\AppData\Local\Programs\wcenter",
            ]),
            Ok(HelperRequest::StopDaemon {
                install_dir: PathBuf::from(r"C:\Users\alice\AppData\Local\Programs\wcenter"),
            })
        );
        assert_eq!(
            parse_helper_args([
                "wcenter-installer.exe",
                "--action=clean-autostart",
                r"--install-dir=D:\wcenter",
            ]),
            Ok(HelperRequest::CleanAutostart {
                install_dir: PathBuf::from(r"D:\wcenter"),
            })
        );
    }

    #[test]
    fn helper_rejects_missing_or_untrusted_arguments() {
        assert_eq!(
            parse_helper_args(["wcenter-installer.exe"]),
            Err(HelperUsageError::MissingAction)
        );
        assert_eq!(
            parse_helper_args(["wcenter-installer.exe", "--action", "stop-daemon"]),
            Err(HelperUsageError::MissingInstallDir)
        );
        assert_eq!(
            parse_helper_args([
                "wcenter-installer.exe",
                "--action",
                "stop-daemon",
                "--install-dir",
                r"relative\wcenter",
            ]),
            Err(HelperUsageError::InstallDirNotAbsolute)
        );
    }

    #[test]
    fn a_stopped_daemon_requires_no_wait() {
        let transport = FakeTransport(Err(io::Error::from_raw_os_error(2)));
        let probe = ScriptedProbe::new([Ok(false)]);
        let clock = FakeClock::new();

        assert_eq!(
            stop_existing_resident(&transport, &probe, &clock, &names()),
            Ok(())
        );
        assert!(clock.sleeps.borrow().is_empty());
    }

    #[test]
    fn a_running_daemon_is_allowed_a_bounded_interval_to_exit() {
        let transport = FakeTransport(Ok(b"OK\n".to_vec()));
        let probe = ScriptedProbe::new([Ok(true), Ok(true), Ok(false)]);
        let clock = FakeClock::new();

        assert_eq!(
            stop_existing_resident(&transport, &probe, &clock, &names()),
            Ok(())
        );
        assert_eq!(clock.sleeps.borrow().len(), 1);
    }

    #[test]
    fn quit_request_and_exit_polling_share_one_deadline() {
        struct SlowQuit<'a>(&'a FakeClock);
        impl ControlTransport for SlowQuit<'_> {
            fn call(&self, _: &str, _: &[u8], deadline: Instant) -> io::Result<Vec<u8>> {
                assert_eq!(deadline, *self.0.now.borrow() + STOP_TIMEOUT);
                *self.0.now.borrow_mut() = deadline - Duration::from_millis(7);
                Ok(b"OK\n".to_vec())
            }
        }
        let clock = FakeClock::new();
        let probe = ScriptedProbe::new([Ok(true), Ok(true), Ok(true)]);
        let result = stop_existing_resident(&SlowQuit(&clock), &probe, &clock, &names());
        assert!(matches!(
            result,
            Err(InstallerHandshakeError::ExitTimeout { .. })
        ));
        assert_eq!(*clock.sleeps.borrow(), [Duration::from_millis(7)]);
    }

    #[test]
    fn a_daemon_that_does_not_exit_aborts_installation() {
        let transport = FakeTransport(Ok(b"OK\n".to_vec()));
        let probe = ScriptedProbe::new(std::iter::repeat_with(|| Ok(true)).take(257));
        let clock = FakeClock::new();

        assert_eq!(
            stop_existing_resident(&transport, &probe, &clock, &names()),
            Err(InstallerHandshakeError::ExitTimeout {
                seconds: STOP_TIMEOUT.as_secs()
            })
        );
    }

    #[test]
    fn a_quit_error_aborts_without_trusting_process_disappearance() {
        let transport = FakeTransport(Err(io::Error::other("access denied")));
        let probe = ScriptedProbe::new([Ok(true)]);
        let clock = FakeClock::new();

        assert!(matches!(
            stop_existing_resident(&transport, &probe, &clock, &names()),
            Err(InstallerHandshakeError::QuitRequest(_))
        ));
    }

    #[test]
    fn a_live_mutex_without_a_control_pipe_aborts_installation() {
        let transport = FakeTransport(Err(io::Error::from_raw_os_error(2)));
        let probe = ScriptedProbe::new([Ok(true)]);
        let clock = FakeClock::new();

        assert!(matches!(
            stop_existing_resident(&transport, &probe, &clock, &names()),
            Err(InstallerHandshakeError::QuitRequest(_))
        ));
        assert!(clock.sleeps.borrow().is_empty());
    }
}
