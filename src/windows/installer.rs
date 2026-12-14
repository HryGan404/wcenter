//! Bounded installer handshake with an existing Windows resident process.

use std::io;
use std::time::{Duration, Instant};

use crate::windows::control::{
    ControlClientError, ControlRequest, ControlTransport, InstanceNames, request_with,
};

pub const STOP_TIMEOUT: Duration = Duration::from_secs(10);
pub const POLL_INTERVAL: Duration = Duration::from_millis(50);
pub const HELPER_ACTION_ENV: &str = "WCENTER_INSTALLER_ACTION";
pub const HELPER_STOP: &str = "stop-daemon";
pub const HELPER_CLEAN_AUTOSTART: &str = "clean-autostart";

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandshakeOutcome {
    NotRunning,
    Stopped,
}

/// Runs one MSI custom action through the same executable as portable and
/// installed wcenter. The environment variable is set only by the MSI action,
/// not exposed in the public CLI vocabulary.
pub fn helper_main() -> u32 {
    match std::env::var(HELPER_ACTION_ENV).as_deref() {
        Ok(HELPER_STOP) => helper_stop_daemon(),
        Ok(HELPER_CLEAN_AUTOSTART) => helper_clean_autostart(),
        Ok(action) => {
            eprintln!("unknown Windows installer action: {action}");
            1601
        }
        Err(_) => {
            eprintln!("missing Windows installer action");
            1601
        }
    }
}

#[cfg(target_os = "windows")]
pub fn current_executable_path() -> io::Result<std::path::PathBuf> {
    std::env::current_exe()?.canonicalize()
}

#[cfg(target_os = "windows")]
fn helper_stop_daemon() -> u32 {
    use crate::windows::control::{NamedPipeTransport, installer_instance_names};

    match installer_instance_names() {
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
fn helper_clean_autostart() -> u32 {
    use crate::windows::autostart::{CurrentUserRun, WindowsAutostart};

    let executable = match current_executable_path() {
        Ok(executable) => executable,
        Err(error) => {
            eprintln!("cannot determine the installed wcenter executable: {error}");
            return 1601;
        }
    };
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
fn helper_clean_autostart() -> u32 {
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

pub fn stop_existing_resident<T, P, C>(
    transport: &T,
    probe: &P,
    clock: &C,
    names: &InstanceNames,
) -> Result<HandshakeOutcome, InstallerHandshakeError>
where
    T: ControlTransport,
    P: ResidentProbe,
    C: Clock,
{
    match request_with(transport, names, ControlRequest::Quit) {
        Ok(output) if output.is_empty() => {}
        Ok(_) => {
            return Err(InstallerHandshakeError::QuitRequest(
                "control daemon returned an unexpected Quit response".into(),
            ));
        }
        Err(ControlClientError::DaemonUnavailable) => return Ok(HandshakeOutcome::NotRunning),
        Err(error) => {
            return Err(InstallerHandshakeError::QuitRequest(error.to_string()));
        }
    }

    let deadline = clock.now() + STOP_TIMEOUT;
    loop {
        let running = probe
            .is_running(names)
            .map_err(|error| InstallerHandshakeError::Probe(error.to_string()))?;
        if !running {
            return Ok(HandshakeOutcome::Stopped);
        }
        if clock.now() >= deadline {
            return Err(InstallerHandshakeError::ExitTimeout {
                seconds: STOP_TIMEOUT.as_secs(),
            });
        }
        clock.sleep(POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::io;
    use std::time::{Duration, Instant};

    use crate::windows::control::{ControlTransport, InstanceNames};

    use super::{
        HandshakeOutcome, InstallerHandshakeError, ResidentProbe, STOP_TIMEOUT,
        stop_existing_resident,
    };

    struct FakeTransport(io::Result<Vec<u8>>);

    impl ControlTransport for FakeTransport {
        fn call(&self, _pipe_name: &str, _request: &[u8]) -> io::Result<Vec<u8>> {
            match &self.0 {
                Ok(response) => Ok(response.clone()),
                Err(error) => Err(match error.raw_os_error() {
                    Some(code) => io::Error::from_raw_os_error(code),
                    None => io::Error::new(error.kind(), error.to_string()),
                }),
            }
        }
    }

    struct Probe;

    impl ResidentProbe for Probe {
        fn is_running(&self, _names: &InstanceNames) -> io::Result<bool> {
            unreachable!()
        }
    }

    struct MutableProbe(RefCell<VecDeque<io::Result<bool>>>);

    impl ResidentProbe for MutableProbe {
        fn is_running(&self, _names: &InstanceNames) -> io::Result<bool> {
            self.0.borrow_mut().pop_front().expect("probe result")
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
    fn a_stopped_daemon_requires_no_wait() {
        let transport = FakeTransport(Err(io::Error::from_raw_os_error(2)));
        let probe = Probe;
        let clock = FakeClock::new();

        assert_eq!(
            stop_existing_resident(&transport, &probe, &clock, &names()),
            Ok(HandshakeOutcome::NotRunning)
        );
        assert!(clock.sleeps.borrow().is_empty());
    }

    #[test]
    fn a_running_daemon_is_allowed_a_bounded_interval_to_exit() {
        let transport = FakeTransport(Ok(b"OK\n".to_vec()));
        let probe = MutableProbe(RefCell::new(VecDeque::from([
            Ok(true),
            Ok(true),
            Ok(false),
        ])));
        let clock = FakeClock::new();

        assert_eq!(
            stop_existing_resident(&transport, &probe, &clock, &names()),
            Ok(HandshakeOutcome::Stopped)
        );
        assert_eq!(clock.sleeps.borrow().len(), 2);
    }

    #[test]
    fn a_daemon_that_does_not_exit_aborts_installation() {
        let transport = FakeTransport(Ok(b"OK\n".to_vec()));
        let probe = MutableProbe(RefCell::new(
            std::iter::repeat_with(|| Ok(true)).take(256).collect(),
        ));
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
        let probe = Probe;
        let clock = FakeClock::new();

        assert!(matches!(
            stop_existing_resident(&transport, &probe, &clock, &names()),
            Err(InstallerHandshakeError::QuitRequest(_))
        ));
    }
}
