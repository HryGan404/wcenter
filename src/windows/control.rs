//! Internal control protocol and local IPC for the Windows resident process.

use std::io;

use crate::application::{ApplicationService, Request, Response, RunState, ServiceError};
use crate::cli;
use crate::system::WindowSystem;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstanceNames {
    pub singleton: String,
    pub pipe: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NamingError {
    InvalidSid,
    InvalidSession,
}

impl std::fmt::Display for NamingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSid => formatter.write_str("the current user SID is not valid"),
            Self::InvalidSession => formatter.write_str("the current Windows session is not valid"),
        }
    }
}

impl std::error::Error for NamingError {}

pub const PRODUCTION_INSTANCE_SUFFIX: &str = "prod";

pub fn instance_names(sid: &str, session_id: u32) -> Result<InstanceNames, NamingError> {
    instance_names_with_suffix(sid, session_id, None)
}

pub fn instance_names_with_suffix(
    sid: &str,
    session_id: u32,
    suffix: Option<&str>,
) -> Result<InstanceNames, NamingError> {
    let valid_sid = sid.starts_with("S-")
        && sid.len() <= 184
        && sid.strip_prefix("S-").is_some_and(|sid| {
            sid.split('-').all(|component| {
                !component.is_empty() && component.bytes().all(|byte| byte.is_ascii_digit())
            })
        });
    if !valid_sid {
        return Err(NamingError::InvalidSid);
    }
    if session_id == u32::MAX {
        return Err(NamingError::InvalidSession);
    }
    let suffix = suffix.map_or_else(String::new, |suffix| format!(".{suffix}"));
    Ok(InstanceNames {
        singleton: format!(r"Local\wcenter.{sid}.session-{session_id}{suffix}.mutex"),
        pipe: format!(r"\\.\pipe\Local\wcenter.{sid}.session-{session_id}{suffix}.control"),
    })
}

pub fn runtime_instance_names(
    sid: &str,
    session_id: u32,
    test_suffix: Option<&str>,
) -> Result<InstanceNames, NamingError> {
    let suffix = test_suffix.unwrap_or(PRODUCTION_INSTANCE_SUFFIX);
    instance_names_with_suffix(sid, session_id, Some(suffix))
}

pub fn production_instance_names(sid: &str, session_id: u32) -> Result<InstanceNames, NamingError> {
    instance_names_with_suffix(sid, session_id, Some(PRODUCTION_INSTANCE_SUFFIX))
}

pub fn instance_names_for_runtime_suffix(
    sid: &str,
    session_id: u32,
    test_suffix: Option<&str>,
) -> Result<InstanceNames, NamingError> {
    runtime_instance_names(sid, session_id, test_suffix)
}

pub fn user_only_sddl(sid: &str) -> Result<String, NamingError> {
    let valid = sid.starts_with("S-")
        && sid.len() <= 184
        && sid.strip_prefix("S-").is_some_and(|sid| {
            sid.split('-').all(|component| {
                !component.is_empty() && component.bytes().all(|byte| byte.is_ascii_digit())
            })
        });
    if !valid {
        return Err(NamingError::InvalidSid);
    }
    Ok(format!("D:P(A;;GA;;;{sid})"))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SingletonAcquisition<G> {
    Acquired(G),
    AlreadyRunning,
}

pub trait SingletonEffect {
    type Guard;

    fn acquire(&self, name: &str) -> io::Result<SingletonAcquisition<Self::Guard>>;
}

#[derive(Debug, Eq, PartialEq)]
pub enum StartOutcome<G, R> {
    Started { instance: G, resident: R },
    AlreadyRunning,
}

#[derive(Debug)]
pub enum StartError<G, E> {
    Singleton(io::Error),
    Resident { instance: G, error: E },
}

pub fn start_with_instance<E, F, R, Error>(
    singleton: &E,
    names: &InstanceNames,
    start_resident: F,
) -> Result<StartOutcome<E::Guard, R>, StartError<E::Guard, Error>>
where
    E: SingletonEffect,
    F: FnOnce() -> Result<R, Error>,
{
    match singleton.acquire(&names.singleton) {
        Ok(SingletonAcquisition::AlreadyRunning) => Ok(StartOutcome::AlreadyRunning),
        Ok(SingletonAcquisition::Acquired(instance)) => match start_resident() {
            Ok(resident) => Ok(StartOutcome::Started { instance, resident }),
            Err(error) => Err(StartError::Resident { instance, error }),
        },
        Err(error) => Err(StartError::Singleton(error)),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlRequest {
    Pause,
    Resume,
    Status,
    Autostart(crate::application::AutostartRequest),
    Quit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlProtocolError {
    Malformed,
}

#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error("invalid control request")]
    InvalidRequest,
    #[error("{0}")]
    Service(#[from] ServiceError),
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ControlClientError {
    #[error("cannot access running wcenter daemon")]
    DaemonUnavailable,
    #[error("Windows control transport failed: {0:?}")]
    Transport(io::ErrorKind),
    #[error("wcenter daemon failed to perform the requested operation")]
    OperationFailed,
    #[error("Windows control transport returned an invalid response")]
    InvalidResponse,
}

pub trait ControlTransport {
    fn call(&self, pipe_name: &str, request: &[u8]) -> io::Result<Vec<u8>>;
}

pub const MAX_REQUEST_BYTES: usize = 64;
pub const MAX_RESPONSE_BYTES: usize = 4096;
const OK_PREFIX: &[u8] = b"OK\n";
const ERROR_PREFIX: &[u8] = b"ERR\n";

pub fn parse_request(bytes: &[u8]) -> Result<ControlRequest, ControlProtocolError> {
    let request = match bytes {
        b"pause\n" => ControlRequest::Pause,
        b"resume\n" => ControlRequest::Resume,
        b"status\n" => ControlRequest::Status,
        b"autostart on\n" => ControlRequest::Autostart(crate::application::AutostartRequest::On),
        b"autostart off\n" => ControlRequest::Autostart(crate::application::AutostartRequest::Off),
        b"autostart status\n" => {
            ControlRequest::Autostart(crate::application::AutostartRequest::Status)
        }
        b"quit\n" => ControlRequest::Quit,
        _ => return Err(ControlProtocolError::Malformed),
    };
    Ok(request)
}

impl ControlRequest {
    pub const fn service_request(self) -> Request {
        match self {
            Self::Pause => Request::Pause,
            Self::Resume => Request::Resume,
            Self::Status => Request::Status,
            Self::Autostart(request) => Request::Autostart(request),
            Self::Quit => Request::Quit,
        }
    }

    pub const fn wire(self) -> &'static [u8] {
        match self {
            Self::Pause => b"pause\n",
            Self::Resume => b"resume\n",
            Self::Status => b"status\n",
            Self::Autostart(crate::application::AutostartRequest::On) => b"autostart on\n",
            Self::Autostart(crate::application::AutostartRequest::Off) => b"autostart off\n",
            Self::Autostart(crate::application::AutostartRequest::Status) => b"autostart status\n",
            Self::Quit => b"quit\n",
        }
    }
}

pub fn format_response(response: Response) -> Result<String, ControlProtocolError> {
    match response {
        Response::Paused | Response::Resumed | Response::Quit => Ok(String::new()),
        Response::Autostart(enabled) => Ok(cli::format_autostart(enabled)),
        Response::Status { state, autostart } => Ok(cli::format_status(
            match state {
                RunState::Active => "active",
                RunState::Paused => "paused",
            },
            autostart,
        )),
        Response::Centered(_) | Response::Skipped(_) => Err(ControlProtocolError::Malformed),
    }
}

pub fn request_with<T: ControlTransport>(
    transport: &T,
    names: &InstanceNames,
    request: ControlRequest,
) -> Result<String, ControlClientError> {
    let response = transport
        .call(&names.pipe, request.wire())
        .map_err(|error| client_error(&error))?;
    decode_response(&response)
}

pub fn client_error(error: &io::Error) -> ControlClientError {
    match error.raw_os_error() {
        Some(2 | 109 | 231) => ControlClientError::DaemonUnavailable,
        _ => ControlClientError::Transport(error.kind()),
    }
}

pub fn encode_response(response: Result<&str, ControlError>) -> Vec<u8> {
    match response {
        Ok(output) => {
            let mut bytes = Vec::with_capacity(OK_PREFIX.len() + output.len());
            bytes.extend_from_slice(OK_PREFIX);
            bytes.extend_from_slice(output.as_bytes());
            bytes
        }
        Err(_) => ERROR_PREFIX.to_vec(),
    }
}

pub fn decode_response(bytes: &[u8]) -> Result<String, ControlClientError> {
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(ControlClientError::InvalidResponse);
    }
    if bytes == ERROR_PREFIX {
        return Err(ControlClientError::OperationFailed);
    }
    let Some(payload) = bytes.strip_prefix(OK_PREFIX) else {
        return Err(ControlClientError::InvalidResponse);
    };
    String::from_utf8(payload.to_vec()).map_err(|_| ControlClientError::InvalidResponse)
}

pub fn handle_request_bytes<F>(bytes: &[u8], mut dispatch: F) -> Vec<u8>
where
    F: FnMut(ControlRequest) -> Result<String, ControlError>,
{
    dispatch_complete_bytes(bytes, &mut dispatch).response
}

pub fn handle_complete_request_bytes<F>(bytes: &[u8], mut dispatch: F) -> Vec<u8>
where
    F: FnMut(ControlRequest) -> Result<String, ControlError>,
{
    dispatch_complete_bytes(bytes, &mut dispatch).response
}

fn dispatch_complete_bytes<F>(bytes: &[u8], dispatch: &mut F) -> DispatchOutcome
where
    F: FnMut(ControlRequest) -> Result<String, ControlError>,
{
    let request = match parse_request(bytes) {
        Ok(request) if bytes.len() <= MAX_REQUEST_BYTES => request,
        _ => return DispatchOutcome::rejected(),
    };
    let response = dispatch(request);
    let quit_accepted =
        request == ControlRequest::Quit && matches!(&response, Ok(output) if output.is_empty());
    DispatchOutcome {
        response: encode_response(
            response
                .as_deref()
                .map_err(|_| ControlError::InvalidRequest),
        ),
        quit_accepted,
    }
}

pub fn dispatch_bytes<W: WindowSystem>(
    service: &ApplicationService<W>,
    bytes: &[u8],
) -> DispatchOutcome {
    if bytes.len() > MAX_REQUEST_BYTES {
        return DispatchOutcome::rejected();
    }
    let request = match parse_request(bytes) {
        Ok(request) => request,
        Err(_) => {
            return DispatchOutcome::rejected();
        }
    };
    let result = service
        .request(request.service_request())
        .map_err(ControlError::Service)
        .and_then(|response| format_response(response).map_err(|_| ControlError::InvalidRequest));
    let quit_accepted =
        matches!(&result, Ok(output) if request == ControlRequest::Quit && output.is_empty());
    DispatchOutcome {
        response: match &result {
            Ok(output) => encode_response(Ok(output)),
            Err(_) => encode_response(Err(ControlError::InvalidRequest)),
        },
        quit_accepted: quit_accepted && service.shutdown().requested(),
    }
}

#[cfg(target_os = "windows")]
#[derive(Default)]
struct CloseGate {
    closed: std::sync::atomic::AtomicBool,
    listeners: std::sync::Mutex<Vec<std::sync::mpsc::Sender<()>>>,
}

#[cfg(target_os = "windows")]
impl CloseGate {
    fn subscribe(&self) -> std::sync::mpsc::Receiver<()> {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut listeners = self.listeners.lock().expect("close gate listeners");
        if self.is_closed() {
            let _ = sender.send(());
        } else {
            listeners.push(sender);
        }
        receiver
    }

    fn close(&self) {
        let mut listeners = self.listeners.lock().expect("close gate listeners");
        self.closed
            .store(true, std::sync::atomic::Ordering::Release);
        for listener in listeners.drain(..) {
            let _ = listener.send(());
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::Acquire)
    }
}

#[derive(Clone, Debug, Default)]
pub struct CloseGateProbe {
    events: std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>,
}

impl CloseGateProbe {
    pub fn events(&self) -> Vec<&'static str> {
        self.events.lock().expect("close gate probe").clone()
    }
}

impl crate::windows::runtime::CleanupStep for CloseGateProbe {
    fn run(&mut self) -> std::io::Result<()> {
        self.events.lock().expect("close gate probe").push("ipc");
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DispatchOutcome {
    pub response: Vec<u8>,
    pub quit_accepted: bool,
}

impl DispatchOutcome {
    pub(crate) fn rejected() -> Self {
        Self {
            response: encode_response(Err(ControlError::InvalidRequest)),
            quit_accepted: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ServeOutcome {
    pub quit: bool,
    pub quit_notified: bool,
}

pub trait ResponseCompletion {
    fn flush(&mut self) -> std::io::Result<()>;
    fn disconnect(&mut self) -> std::io::Result<()>;
}

#[cfg(any(target_os = "windows", test))]
trait ControlIo: ResponseCompletion {
    fn read_request(&mut self) -> io::Result<Option<Vec<u8>>>;
    fn write_response(&mut self, response: &[u8]) -> io::Result<()>;
}

#[cfg(any(target_os = "windows", test))]
trait ControlDispatcher {
    fn dispatch(&mut self, bytes: &[u8]) -> DispatchOutcome;
}

#[cfg(any(target_os = "windows", test))]
trait QuitCompletionSignal {
    fn signal(&mut self) -> io::Result<()>;
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Default)]
struct QuitCompletionGate {
    notification_succeeded: std::sync::atomic::AtomicBool,
    claim: std::sync::Mutex<()>,
}

#[cfg(any(target_os = "windows", test))]
impl QuitCompletionGate {
    fn complete_once<F>(&self, complete: F) -> io::Result<bool>
    where
        F: FnOnce() -> io::Result<()>,
    {
        let _claim = self.claim.lock().expect("quit completion claim");
        if self
            .notification_succeeded
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(false);
        }
        complete()?;
        self.notification_succeeded
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(true)
    }

    fn notification_succeeded(&self) -> bool {
        self.notification_succeeded
            .load(std::sync::atomic::Ordering::Acquire)
    }
}

#[cfg(any(target_os = "windows", test))]
fn serve_one<I, D, S, F>(
    io: &mut I,
    dispatcher: &mut D,
    quit_completion: &QuitCompletionGate,
    signal: &mut S,
    log: &mut F,
) -> io::Result<ServeOutcome>
where
    I: ControlIo,
    D: ControlDispatcher,
    S: QuitCompletionSignal,
    F: FnMut(&str) + ?Sized,
{
    let Some(bytes) = io.read_request()? else {
        return Ok(ServeOutcome::default());
    };
    let outcome = if bytes.len() > MAX_REQUEST_BYTES {
        DispatchOutcome::rejected()
    } else {
        dispatcher.dispatch(&bytes)
    };
    let write_error = io.write_response(&outcome.response).err();
    let flush_error = io.flush().err();
    let disconnect_error = io.disconnect().err();
    for (step, error) in [
        ("write", write_error.as_ref()),
        ("flush", flush_error.as_ref()),
        ("disconnect", disconnect_error.as_ref()),
    ] {
        if let Some(error) = error {
            log(&format!("control-response {step} failed: {error}"));
        }
    }

    if outcome.quit_accepted {
        let quit_notified = match quit_completion.complete_once(|| signal.signal()) {
            Ok(_) => quit_completion.notification_succeeded(),
            Err(error) => {
                log(&format!("control-quit completion failed: {error}"));
                false
            }
        };
        return Ok(ServeOutcome {
            quit: true,
            quit_notified,
        });
    }

    write_error
        .or(flush_error)
        .or(disconnect_error)
        .map_or(Ok(ServeOutcome::default()), Err)
}

#[cfg(any(target_os = "windows", test))]
trait ControlLifecycle {
    fn serve_one(&mut self) -> io::Result<ServeOutcome>;
    fn main_loop_stopped(&self) -> bool;
    fn request_runtime_exit(&mut self, reason: &str) -> Result<(), String>;
    fn is_closed(&self) -> bool;
}

#[cfg(any(target_os = "windows", test))]
fn run_control_lifecycle<L, F>(lifecycle: &mut L, log: &mut F) -> io::Result<()>
where
    L: ControlLifecycle,
    F: FnMut(&str) + ?Sized,
{
    let mut quit_pending = false;
    loop {
        if lifecycle.is_closed() {
            return Ok(());
        }
        if quit_pending {
            if lifecycle.main_loop_stopped() {
                return Ok(());
            }
            if let Err(error) = lifecycle
                .request_runtime_exit("accepted Quit is still waiting for message-loop exit")
            {
                log(&format!(
                    "failed to wake the Windows message loop after accepted Quit: {error}"
                ));
            }
            if lifecycle.main_loop_stopped() {
                return Ok(());
            }
        }
        let outcome = match lifecycle.serve_one() {
            Ok(outcome) => outcome,
            Err(error) => {
                log(&format!("Windows control channel request failed: {error}"));
                if quit_pending && lifecycle.main_loop_stopped() {
                    return Ok(());
                }
                continue;
            }
        };
        if lifecycle.main_loop_stopped() {
            return Ok(());
        }
        if !outcome.quit {
            continue;
        }
        log(
            "accepted Windows Quit was not confirmed by the message loop; keeping control-channel alive",
        );
        if !outcome.quit_notified {
            if let Err(error) = lifecycle.request_runtime_exit(
                "accepted Quit completed without a successful completion notification",
            ) {
                log(&format!(
                    "failed to wake the Windows message loop after accepted Quit: {error}"
                ));
            }
        }
        quit_pending = true;
        if lifecycle.main_loop_stopped() {
            return Ok(());
        }
    }
}

#[cfg(target_os = "windows")]
mod native {
    use std::io;
    use std::ptr;
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_MORE_DATA,
        ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ,
        GENERIC_WRITE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    };
    use windows_sys::Win32::Security::{
        PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT, WaitNamedPipeW,
    };
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, GetCurrentProcess, GetCurrentProcessId, OpenProcessToken,
        WaitForSingleObject,
    };

    use crate::windows::hotkey::MessageWindowHandle;

    use super::{
        CloseGate, ControlTransport, InstanceNames, MAX_RESPONSE_BYTES, ResponseCompletion,
        SingletonAcquisition, SingletonEffect, instance_names_for_runtime_suffix,
    };

    const PIPE_TIMEOUT_MS: u32 = 5_000;
    const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            // SAFETY: this wrapper uniquely owns the handle.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

    impl Drop for SecurityDescriptor {
        fn drop(&mut self) {
            // SAFETY: the descriptor is allocated by the SDDL conversion API.
            unsafe {
                windows_sys::Win32::Foundation::LocalFree(self.0.cast());
            }
        }
    }

    impl SecurityDescriptor {
        fn for_sid(sid: &str) -> io::Result<Self> {
            let sddl = super::user_only_sddl(sid)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            let sddl = wide(&sddl);
            let mut descriptor = ptr::null_mut();
            // SAFETY: `sddl` is NUL-terminated and the output pointer is valid.
            if unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    1,
                    &mut descriptor,
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(last_error());
            }
            Ok(Self(descriptor))
        }

        fn attributes(&mut self) -> SECURITY_ATTRIBUTES {
            SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: self.0,
                bInheritHandle: 0,
            }
        }
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain([0]).collect()
    }

    fn last_error() -> io::Error {
        io::Error::last_os_error()
    }

    pub fn native_instance_names() -> io::Result<InstanceNames> {
        native_instance_names_with_suffix(None)
    }

    pub fn native_instance_names_with_suffix(suffix: Option<&str>) -> io::Result<InstanceNames> {
        let sid = current_user_sid()?;
        // SAFETY: no pointer arguments are involved.
        let process = unsafe { GetCurrentProcessId() };
        let mut session = 0;
        // SAFETY: `session` points to writable storage.
        if unsafe { ProcessIdToSessionId(process, &mut session) } == 0 {
            return Err(last_error());
        }
        instance_names_for_runtime_suffix(&sid, session, suffix)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
    }

    pub fn installer_instance_names() -> io::Result<InstanceNames> {
        native_instance_names()
    }

    pub(crate) fn current_user_sid() -> io::Result<String> {
        let mut token: HANDLE = ptr::null_mut();
        // SAFETY: this is the current-process pseudohandle and `token` is output.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(last_error());
        }
        let token = OwnedHandle(token);
        let mut needed = 0;
        // SAFETY: the sizing call intentionally uses a null output buffer.
        unsafe {
            windows_sys::Win32::Security::GetTokenInformation(
                token.0,
                TokenUser,
                ptr::null_mut(),
                0,
                &mut needed,
            );
        }
        let mut buffer = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
        // SAFETY: the allocation covers at least `needed` writable bytes.
        if unsafe {
            windows_sys::Win32::Security::GetTokenInformation(
                token.0,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        } == 0
        {
            return Err(last_error());
        }
        // SAFETY: TokenUser initialized a TOKEN_USER at the start of the buffer.
        let user = unsafe { &*(buffer.as_ptr().cast::<TOKEN_USER>()) };
        let mut value = ptr::null_mut();
        // SAFETY: the SID lives in `buffer` and `value` is an output pointer.
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut value) } == 0 {
            return Err(last_error());
        }
        let mut length = 0;
        // SAFETY: LocalAlloc returned a NUL-terminated UTF-16 string.
        while unsafe { *value.add(length) } != 0 {
            length += 1;
        }
        // SAFETY: `length` units precede the terminator.
        let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(value, length) });
        // SAFETY: the converted string belongs to LocalAlloc.
        unsafe {
            windows_sys::Win32::Foundation::LocalFree(value.cast());
        }
        Ok(sid)
    }

    pub struct NamedMutex {
        _handle: OwnedHandle,
    }

    pub struct NativeSingleton;

    impl SingletonEffect for NativeSingleton {
        type Guard = NamedMutex;

        fn acquire(&self, name: &str) -> io::Result<SingletonAcquisition<Self::Guard>> {
            let name = wide(name);
            let sid = current_user_sid()?;
            let mut descriptor = SecurityDescriptor::for_sid(&sid)?;
            let attributes = descriptor.attributes();
            // SAFETY: `name` is NUL-terminated UTF-16.
            let handle = unsafe { CreateMutexW(&attributes, 0, name.as_ptr()) };
            if handle.is_null() {
                return Err(last_error());
            }
            let handle = OwnedHandle(handle);
            // SAFETY: CreateMutexW reports an existing name through last error.
            if unsafe { windows_sys::Win32::Foundation::GetLastError() } == ERROR_ALREADY_EXISTS {
                return Ok(SingletonAcquisition::AlreadyRunning);
            }
            Ok(SingletonAcquisition::Acquired(NamedMutex {
                _handle: handle,
            }))
        }
    }

    pub struct NamedPipeTransport {
        response: Option<Vec<u8>>,
        calls: std::sync::Mutex<Vec<(String, Vec<u8>)>>,
    }

    impl NamedPipeTransport {
        pub const fn new() -> Self {
            Self {
                response: None,
                calls: std::sync::Mutex::new(Vec::new()),
            }
        }

        #[cfg(test)]
        pub(crate) fn with_response(response: Vec<u8>) -> Self {
            Self {
                response: Some(response),
                calls: std::sync::Mutex::new(Vec::new()),
            }
        }

        #[cfg(test)]
        pub(crate) fn calls(&self) -> Vec<(String, Vec<u8>)> {
            self.calls.lock().expect("transport calls").clone()
        }
    }

    impl Default for NamedPipeTransport {
        fn default() -> Self {
            Self::new()
        }
    }

    impl ControlTransport for NamedPipeTransport {
        fn call(&self, pipe_name: &str, request: &[u8]) -> io::Result<Vec<u8>> {
            self.calls
                .lock()
                .expect("transport calls")
                .push((pipe_name.into(), request.to_vec()));
            if let Some(response) = &self.response {
                return Ok(response.clone());
            }
            let name = wide(pipe_name);
            // SAFETY: all buffers and the NUL-terminated name are valid.
            let mut handle = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    ptr::null(),
                    OPEN_EXISTING,
                    0,
                    ptr::null_mut(),
                )
            };
            if handle as isize == -1 && last_error().raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
            {
                // The only instance is being served. Wait briefly rather than
                // reporting a reachable daemon as unavailable.
                if unsafe { WaitNamedPipeW(name.as_ptr(), 1_000) } != 0 {
                    handle = unsafe {
                        CreateFileW(
                            name.as_ptr(),
                            GENERIC_READ | GENERIC_WRITE,
                            FILE_SHARE_READ | FILE_SHARE_WRITE,
                            ptr::null(),
                            OPEN_EXISTING,
                            0,
                            ptr::null_mut(),
                        )
                    };
                }
            }
            if handle as isize == -1 {
                return Err(last_error());
            }
            let handle = OwnedHandle(handle);
            let mode = PIPE_READMODE_MESSAGE;
            // SAFETY: the connected pipe can be switched to message reads.
            if unsafe {
                windows_sys::Win32::System::Pipes::SetNamedPipeHandleState(
                    handle.0,
                    &mode,
                    ptr::null(),
                    ptr::null(),
                )
            } == 0
            {
                return Err(last_error());
            }
            let mut written = 0;
            // SAFETY: `request` covers `request.len()` readable bytes.
            if unsafe {
                WriteFile(
                    handle.0,
                    request.as_ptr(),
                    request.len() as u32,
                    &mut written,
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(last_error());
            }
            let mut response = vec![0u8; MAX_RESPONSE_BYTES];
            let mut read = 0;
            // SAFETY: the response vector has the declared capacity.
            if unsafe {
                ReadFile(
                    handle.0,
                    response.as_mut_ptr(),
                    response.len() as u32,
                    &mut read,
                    ptr::null_mut(),
                )
            } == 0
            {
                let error = last_error();
                if error.raw_os_error() != Some(ERROR_MORE_DATA as i32) {
                    return Err(error);
                }
            }
            response.truncate(read as usize);
            Ok(response)
        }
    }

    pub struct ControlServer {
        handle: OwnedHandle,
    }

    // SAFETY: this is an owned Win32 handle, not a Rust reference. It moves
    // exactly once from the startup thread to the one IPC thread.
    unsafe impl Send for ControlServer {}

    impl ControlServer {
        pub fn create(pipe_name: &str) -> io::Result<Self> {
            let sid = current_user_sid()?;
            let mut descriptor = SecurityDescriptor::for_sid(&sid)?;
            let attributes = descriptor.attributes();
            let name = wide(pipe_name);
            // SAFETY: the name is NUL-terminated and all mode flags are constants.
            let handle = unsafe {
                CreateNamedPipeW(
                    name.as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                    PIPE_TYPE_MESSAGE
                        | PIPE_READMODE_MESSAGE
                        | PIPE_WAIT
                        | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    4096,
                    4096,
                    PIPE_TIMEOUT_MS,
                    &attributes,
                )
            };
            if handle as isize == -1 {
                return Err(last_error());
            }
            Ok(Self {
                handle: OwnedHandle(handle),
            })
        }

        fn discard_current_instance(&mut self) -> io::Result<()> {
            // SAFETY: this owns the server end of the current instance.
            if unsafe { DisconnectNamedPipe(self.handle.0) } == 0 {
                return Err(last_error());
            }
            Ok(())
        }

        fn connect(&mut self, stop: &mpsc::Receiver<()>) -> io::Result<bool> {
            // SAFETY: valid default event attributes and a named output handle.
            let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
            if event.is_null() {
                return Err(last_error());
            }
            let event = OwnedHandle(event);
            let mut overlapped = OVERLAPPED {
                hEvent: event.0,
                ..Default::default()
            };
            // SAFETY: handle and overlapped remain alive until completion.
            let pending = if unsafe { ConnectNamedPipe(self.handle.0, &mut overlapped) } == 0 {
                let error = last_error();
                match error.raw_os_error().map(|code| code as u32) {
                    Some(ERROR_PIPE_CONNECTED) => return Ok(true),
                    Some(ERROR_IO_PENDING) => true,
                    _ => return Err(error),
                }
            } else {
                false
            };
            if pending {
                let deadline =
                    std::time::Instant::now() + Duration::from_millis(PIPE_TIMEOUT_MS.into());
                loop {
                    // SAFETY: the event handle remains valid for this wait.
                    let wait = unsafe { WaitForSingleObject(event.0, 50) };
                    if wait == WAIT_OBJECT_0 {
                        break;
                    }
                    if wait != WAIT_TIMEOUT {
                        return Err(last_error());
                    }
                    if stop.try_recv().is_ok() || std::time::Instant::now() >= deadline {
                        self.cancel_pending(&mut overlapped)?;
                        // SAFETY: cancellation does not release OVERLAPPED/event
                        // until the kernel has completed the operation.
                        if unsafe { WaitForSingleObject(event.0, PIPE_TIMEOUT_MS) } != WAIT_OBJECT_0
                        {
                            return Err(last_error());
                        }
                        let mut transferred = 0;
                        if unsafe {
                            GetOverlappedResult(self.handle.0, &overlapped, &mut transferred, 0)
                        } == 0
                        {
                            let error = last_error();
                            if error.raw_os_error() != Some(ERROR_OPERATION_ABORTED as i32) {
                                return Err(error);
                            }
                        }
                        return Ok(false);
                    }
                }
                let mut transferred = 0;
                if unsafe { GetOverlappedResult(self.handle.0, &overlapped, &mut transferred, 0) }
                    == 0
                {
                    return Err(last_error());
                }
            }
            Ok(true)
        }

        fn cancel_pending(&self, overlapped: *mut OVERLAPPED) -> io::Result<()> {
            // SAFETY: `overlapped` identifies one operation started on this handle.
            if unsafe { CancelIoEx(self.handle.0, overlapped) } == 0 {
                let error = last_error();
                if error.raw_os_error()
                    != Some(windows_sys::Win32::Foundation::ERROR_NOT_FOUND as i32)
                {
                    return Err(error);
                }
            }
            Ok(())
        }

        fn flush_response(&self) -> io::Result<()> {
            // SAFETY: the server still owns the connected pipe instance.
            if unsafe { windows_sys::Win32::Storage::FileSystem::FlushFileBuffers(self.handle.0) }
                == 0
            {
                Err(last_error())
            } else {
                Ok(())
            }
        }

        #[cfg(test)]
        pub(crate) fn serve_oversized_for_test(
            &mut self,
            service: &crate::application::ApplicationService<
                crate::windows::window::WindowsWindowSystem<crate::windows::window::RuntimeNative>,
            >,
        ) -> io::Result<()> {
            use std::sync::Arc;

            let stop = Arc::new(CloseGate::default());
            let receiver = stop.subscribe();
            self.connect(&receiver)?;
            let gate = super::QuitCompletionGate::default();
            let outcome = super::dispatch_bytes(service, b"status\n");
            let handle = MessageWindowHandle::synthetic(outcome);
            let mut signal = NativeQuitSignal::new(&handle);
            let mut io = NativeIo {
                server: self,
                stop: &receiver,
            };
            super::serve_one(&mut io, &mut &handle, &gate, &mut signal, &mut |_| {}).map(|_| ())
        }
    }

    impl ResponseCompletion for ControlServer {
        fn flush(&mut self) -> io::Result<()> {
            self.flush_response()
        }

        fn disconnect(&mut self) -> io::Result<()> {
            self.discard_current_instance()
        }
    }

    pub struct IpcThread {
        gate: Arc<CloseGate>,
        join: Option<std::thread::JoinHandle<()>>,
    }

    pub enum IpcStopError {
        TimedOut,
        Panicked,
    }

    impl IpcStopError {
        fn into_io_error(self) -> io::Error {
            match self {
                Self::TimedOut => io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the Windows control-channel thread did not stop within 5 seconds",
                ),
                Self::Panicked => io::Error::other("the Windows control-channel thread panicked"),
            }
        }
    }

    impl IpcThread {
        pub fn start(
            pipe_name: String,
            handle: MessageWindowHandle,
            diagnostics: std::sync::Arc<dyn crate::effects::diagnostics::Diagnostics + Send + Sync>,
        ) -> io::Result<Self> {
            let server = ControlServer::create(&pipe_name)?;
            let gate = Arc::new(CloseGate::default());
            let server_gate = Arc::clone(&gate);
            let quit_completion = super::QuitCompletionGate::default();
            let (visible, visibility) = mpsc::channel();
            let join = std::thread::spawn(move || {
                let stop = server_gate.subscribe();
                let _ = visible.send(());
                let mut lifecycle = IpcLifecycle {
                    server,
                    handle,
                    stop,
                    diagnostics,
                    quit_completion,
                };
                let lifecycle_diagnostics = Arc::clone(&lifecycle.diagnostics);
                let _ = super::run_control_lifecycle(&mut lifecycle, &mut |message| {
                    lifecycle_diagnostics.control_error(message)
                });
            });
            if visibility.recv_timeout(CONTROL_TIMEOUT).is_err() {
                gate.close();
                let _ = join.join();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "named-pipe thread did not become ready",
                ));
            }
            Ok(Self {
                gate,
                join: Some(join),
            })
        }

        pub fn stop(&mut self) -> Result<(), IpcStopError> {
            self.gate.close();
            let deadline = std::time::Instant::now() + CONTROL_TIMEOUT;
            while !self
                .join
                .as_ref()
                .is_some_and(std::thread::JoinHandle::is_finished)
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            if !self
                .join
                .as_ref()
                .is_some_and(std::thread::JoinHandle::is_finished)
            {
                return Err(IpcStopError::TimedOut);
            }
            let join_error = self
                .join
                .take()
                .and_then(|join| join.join().err())
                .map(|_| IpcStopError::Panicked);
            join_error.map_or(Ok(()), Err)
        }
    }

    impl crate::windows::runtime::CleanupStep for std::sync::Mutex<IpcThread> {
        fn run(&mut self) -> io::Result<()> {
            self.get_mut()
                .map_err(|_| io::Error::other("the IPC thread mutex is poisoned"))?
                .stop()
                .map_err(IpcStopError::into_io_error)
        }
    }

    impl crate::windows::runtime::CleanupStep for NamedMutex {
        #[allow(clippy::unnecessary_wraps)]
        fn run(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl crate::windows::runtime::CleanupStep for std::sync::Arc<CloseGate> {
        fn run(&mut self) -> io::Result<()> {
            self.close();
            Ok(())
        }
    }

    pub(super) struct NativeQuitSignal<'a> {
        handle: &'a MessageWindowHandle,
    }

    #[cfg(test)]
    impl<'a> NativeQuitSignal<'a> {
        pub(super) fn new(handle: &'a MessageWindowHandle) -> Self {
            Self { handle }
        }
    }

    impl super::QuitCompletionSignal for NativeQuitSignal<'_> {
        fn signal(&mut self) -> io::Result<()> {
            self.handle
                .post_ipc_write_complete()
                .map_err(|error| io::Error::other(error.to_string()))
        }
    }

    impl super::ControlDispatcher for &MessageWindowHandle {
        fn dispatch(&mut self, bytes: &[u8]) -> super::DispatchOutcome {
            let (reply, response) = mpsc::channel();
            let Some(reply) = self
                .post_bytes(bytes.to_vec(), reply)
                .ok()
                .and_then(|()| response.recv_timeout(CONTROL_TIMEOUT).ok())
            else {
                return super::DispatchOutcome::rejected();
            };
            super::DispatchOutcome {
                response: reply.response,
                quit_accepted: reply.quit_accepted,
            }
        }
    }

    struct IpcLifecycle {
        server: ControlServer,
        handle: MessageWindowHandle,
        stop: mpsc::Receiver<()>,
        diagnostics: Arc<dyn crate::effects::diagnostics::Diagnostics + Send + Sync>,
        quit_completion: super::QuitCompletionGate,
    }

    impl super::ControlLifecycle for IpcLifecycle {
        fn serve_one(&mut self) -> io::Result<super::ServeOutcome> {
            serve_one(
                &mut self.server,
                &self.handle,
                &self.stop,
                self.diagnostics.as_ref(),
                &self.quit_completion,
            )
        }

        fn main_loop_stopped(&self) -> bool {
            self.handle.main_loop_stopped()
        }

        fn request_runtime_exit(&mut self, reason: &str) -> Result<(), String> {
            self.handle
                .request_runtime_exit(
                    crate::windows::hotkey::RuntimeExitReason::CompletionPostFailed(reason.into()),
                )
                .map_err(|error| error.to_string())
        }

        fn is_closed(&self) -> bool {
            self.stop.try_recv().is_ok()
        }
    }

    struct NativeIo<'a> {
        server: &'a mut ControlServer,
        stop: &'a mpsc::Receiver<()>,
    }

    impl super::ResponseCompletion for NativeIo<'_> {
        fn flush(&mut self) -> io::Result<()> {
            self.server.flush_response()
        }

        fn disconnect(&mut self) -> io::Result<()> {
            self.server.discard_current_instance()
        }
    }

    impl super::ControlIo for NativeIo<'_> {
        fn read_request(&mut self) -> io::Result<Option<Vec<u8>>> {
            let mut bytes = vec![0u8; super::MAX_REQUEST_BYTES + 1];
            let mut read = 0;
            if let Err(error) = overlapped_io(
                self.server.handle.0,
                Some(self.stop),
                |overlapped| self.server.cancel_pending(overlapped),
                |event, bytes_read| {
                    // SAFETY: server owns the connected handle and `bytes` is writable.
                    unsafe {
                        ReadFile(
                            self.server.handle.0,
                            bytes.as_mut_ptr(),
                            bytes.len() as u32,
                            bytes_read,
                            event,
                        )
                    }
                },
                &mut read,
            ) {
                if error.raw_os_error() == Some(ERROR_MORE_DATA as i32) {
                    bytes.resize(super::MAX_REQUEST_BYTES + 1, 0);
                    return Ok(Some(bytes));
                }
                if error.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
                    return Ok(None);
                }
                return Err(error);
            }
            bytes.truncate(read as usize);
            Ok(Some(bytes))
        }

        fn write_response(&mut self, response: &[u8]) -> io::Result<()> {
            write_response(self.server, self.stop, response)
        }
    }

    fn serve_one(
        server: &mut ControlServer,
        handle: &MessageWindowHandle,
        stop: &mpsc::Receiver<()>,
        diagnostics: &(dyn crate::effects::diagnostics::Diagnostics + Send + Sync),
        quit_completion: &super::QuitCompletionGate,
    ) -> io::Result<super::ServeOutcome> {
        match server.connect(stop) {
            Ok(connected) if connected => {}
            Ok(_) => return Err(io::Error::new(io::ErrorKind::TimedOut, "pipe stopped")),
            Err(error) => return Err(error),
        }
        let mut io = NativeIo { server, stop };
        let mut dispatcher = handle;
        super::serve_one(
            &mut io,
            &mut dispatcher,
            quit_completion,
            &mut NativeQuitSignal { handle },
            &mut |message| diagnostics.control_error(message),
        )
    }

    fn write_response(
        server: &ControlServer,
        stop: &mpsc::Receiver<()>,
        response: &[u8],
    ) -> io::Result<()> {
        let mut written = 0;
        overlapped_io(
            server.handle.0,
            Some(stop),
            |overlapped| server.cancel_pending(overlapped),
            |event, bytes_written| {
                // SAFETY: the server handle and response bytes are valid.
                unsafe {
                    WriteFile(
                        server.handle.0,
                        response.as_ptr(),
                        response.len() as u32,
                        bytes_written,
                        event,
                    )
                }
            },
            &mut written,
        )
    }

    #[cfg(test)]
    #[derive(Default)]
    pub(super) struct SyntheticIo {
        write_error: Option<io::ErrorKind>,
        flush_error: Option<io::ErrorKind>,
        disconnect_error: Option<io::ErrorKind>,
        request: Option<Vec<u8>>,
        written: Option<Arc<std::sync::Mutex<Vec<u8>>>>,
    }

    #[cfg(test)]
    impl SyntheticIo {
        pub(super) fn new(
            request: Vec<u8>,
            write_error: Option<io::ErrorKind>,
            flush_error: Option<io::ErrorKind>,
            disconnect_error: Option<io::ErrorKind>,
            written: Option<Arc<std::sync::Mutex<Vec<u8>>>>,
        ) -> Self {
            Self {
                write_error,
                flush_error,
                disconnect_error,
                request: Some(request),
                written,
            }
        }

        pub(super) fn reset_request(&mut self, request: Vec<u8>) {
            self.request = Some(request);
        }

        pub(super) fn allow_response_writes(&mut self) {
            self.write_error = None;
        }
    }

    #[cfg(test)]
    impl super::ResponseCompletion for SyntheticIo {
        fn flush(&mut self) -> io::Result<()> {
            self.flush_error
                .map_or(Ok(()), |kind| Err(io::Error::new(kind, "flush failed")))
        }

        fn disconnect(&mut self) -> io::Result<()> {
            self.disconnect_error.map_or(Ok(()), |kind| {
                Err(io::Error::new(kind, "disconnect failed"))
            })
        }
    }

    #[cfg(test)]
    impl super::ControlIo for SyntheticIo {
        fn read_request(&mut self) -> io::Result<Option<Vec<u8>>> {
            Ok(self.request.take())
        }

        fn write_response(&mut self, response: &[u8]) -> io::Result<()> {
            if let Some(written) = &self.written {
                written
                    .lock()
                    .expect("synthetic response")
                    .extend_from_slice(response);
            }
            self.write_error
                .map_or(Ok(()), |kind| Err(io::Error::new(kind, "write failed")))
        }
    }

    fn overlapped_io<F, C>(
        handle: HANDLE,
        stop: Option<&mpsc::Receiver<()>>,
        cancel: C,
        start: F,
        transferred: &mut u32,
    ) -> io::Result<()>
    where
        F: FnOnce(*mut OVERLAPPED, *mut u32) -> i32,
        C: Fn(*mut OVERLAPPED) -> io::Result<()>,
    {
        // SAFETY: valid default event attributes and a named output handle.
        let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if event.is_null() {
            return Err(last_error());
        }
        let event = OwnedHandle(event);
        let mut overlapped = OVERLAPPED {
            hEvent: event.0,
            ..Default::default()
        };
        let mut ignored = 0;
        let result = start(&mut overlapped, &mut ignored);
        if result == 0 {
            let error = last_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
            let deadline =
                std::time::Instant::now() + Duration::from_millis(PIPE_TIMEOUT_MS.into());
            loop {
                // SAFETY: `event` remains alive for this wait.
                let wait = unsafe { WaitForSingleObject(event.0, 50) };
                if wait == WAIT_OBJECT_0 {
                    break;
                }
                if wait != WAIT_TIMEOUT {
                    return Err(last_error());
                }
                if stop.is_some_and(|stop| stop.try_recv().is_ok()) {
                    cancel(&mut overlapped)?;
                    // SAFETY: cancellation still requires waiting for completion
                    // before OVERLAPPED, event, and caller buffers leave scope.
                    if unsafe { WaitForSingleObject(event.0, PIPE_TIMEOUT_MS) } != WAIT_OBJECT_0 {
                        return Err(last_error());
                    }
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    cancel(&mut overlapped)?;
                    if unsafe { WaitForSingleObject(event.0, PIPE_TIMEOUT_MS) } != WAIT_OBJECT_0 {
                        return Err(last_error());
                    }
                    break;
                }
            }
            // SAFETY: `overlapped` initialized this operation and is complete.
            if unsafe { GetOverlappedResult(handle, &overlapped, transferred, 0) } == 0 {
                let error = last_error();
                if error.raw_os_error() != Some(ERROR_OPERATION_ABORTED as i32) {
                    return Err(error);
                }
            }
        } else {
            // SAFETY: a synchronous completion populated the byte count.
            *transferred = ignored;
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
pub use native::{
    IpcStopError, IpcThread, NamedPipeTransport, NativeSingleton, installer_instance_names,
    native_instance_names, native_instance_names_with_suffix,
};

pub fn request<T: ControlTransport>(
    transport: &T,
    names: &InstanceNames,
    request: ControlRequest,
) -> Result<String, ControlClientError> {
    request_with(transport, names, request)
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "windows")]
    use super::native::NativeQuitSignal;
    #[cfg(target_os = "windows")]
    use super::native::SyntheticIo;
    use super::*;
    use crate::system::WindowSystem;
    #[cfg(target_os = "windows")]
    use crate::windows::hotkey::MessageWindowHandle;
    use std::io;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[cfg(target_os = "windows")]
    #[test]
    fn oversized_native_pipe_request_receives_err_before_disconnect() {
        use crate::application::ApplicationService;

        let fixture = PipeFixture::create("oversized");
        let service = ApplicationService::new(
            crate::windows::window::WindowsWindowSystem::new(
                crate::windows::window::RuntimeNative::new(true).expect("control native"),
            ),
            TestAutostart,
        );
        let mut server = fixture.server();
        let client = fixture.spawn_client(vec![b'x'; MAX_REQUEST_BYTES + 32]);
        server
            .serve_oversized_for_test(&service)
            .expect("serve malformed request");
        assert_eq!(
            client
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("ERR response"),
            b"ERR\n"
        );
    }

    struct ScriptedIo {
        request: Option<Vec<u8>>,
        write_error: Option<io::ErrorKind>,
        flush_error: Option<io::ErrorKind>,
        disconnect_error: Option<io::ErrorKind>,
        written: Vec<u8>,
        attempts: Vec<&'static str>,
    }

    impl ScriptedIo {
        fn accepted_quit() -> Self {
            Self {
                request: Some(b"quit\n".to_vec()),
                write_error: None,
                flush_error: None,
                disconnect_error: None,
                written: Vec::new(),
                attempts: Vec::new(),
            }
        }
    }

    impl super::ResponseCompletion for ScriptedIo {
        fn flush(&mut self) -> io::Result<()> {
            self.attempts.push("flush");
            self.flush_error
                .map_or(Ok(()), |kind| Err(io::Error::new(kind, "flush failed")))
        }

        fn disconnect(&mut self) -> io::Result<()> {
            self.attempts.push("disconnect");
            self.disconnect_error.map_or(Ok(()), |kind| {
                Err(io::Error::new(kind, "disconnect failed"))
            })
        }
    }

    impl super::ControlIo for ScriptedIo {
        fn read_request(&mut self) -> io::Result<Option<Vec<u8>>> {
            self.attempts.push("read");
            Ok(self.request.take())
        }

        fn write_response(&mut self, response: &[u8]) -> io::Result<()> {
            self.attempts.push("write");
            if let Some(kind) = self.write_error {
                return Err(io::Error::new(kind, "write failed"));
            }
            self.written.extend_from_slice(response);
            Ok(())
        }
    }

    struct StaticDispatcher<W>(ApplicationService<W>, DispatchOutcome);

    impl<W: WindowSystem> super::ControlDispatcher for StaticDispatcher<W> {
        fn dispatch(&mut self, bytes: &[u8]) -> DispatchOutcome {
            let dispatched = dispatch_bytes(&self.0, bytes);
            DispatchOutcome {
                response: self.1.response.clone(),
                quit_accepted: dispatched.quit_accepted,
            }
        }
    }

    #[derive(Default)]
    struct CountingSignal(Arc<AtomicUsize>);

    impl super::QuitCompletionSignal for CountingSignal {
        fn signal(&mut self) -> io::Result<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn accepted_quit_signals_shutdown_even_when_response_write_fails() {
        let mut io = ScriptedIo::accepted_quit();
        io.write_error = Some(io::ErrorKind::BrokenPipe);
        let service = ApplicationService::new(TestWindow, TestAutostart);
        assert!(matches!(service.request(Request::Quit), Ok(Response::Quit)));
        let mut dispatcher = StaticDispatcher(
            service,
            DispatchOutcome {
                response: b"OK\n".to_vec(),
                quit_accepted: true,
            },
        );
        let gate = super::QuitCompletionGate::default();
        let mut signal = CountingSignal::default();
        let mut logs = Vec::new();

        let outcome = super::serve_one(
            &mut io,
            &mut dispatcher,
            &gate,
            &mut signal,
            &mut |message| logs.push(message.to_owned()),
        )
        .expect("accepted quit");

        assert_eq!(
            outcome,
            super::ServeOutcome {
                quit: true,
                quit_notified: true,
            }
        );
        assert_eq!(signal.0.load(Ordering::SeqCst), 1);
        assert_eq!(io.attempts, ["read", "write", "flush", "disconnect"]);
        assert_eq!(logs, ["control-response write failed: write failed"]);
    }

    #[test]
    fn accepted_quit_signals_shutdown_after_flush_and_disconnect_failures() {
        let mut io = ScriptedIo::accepted_quit();
        io.flush_error = Some(io::ErrorKind::BrokenPipe);
        io.disconnect_error = Some(io::ErrorKind::ConnectionReset);
        let service = ApplicationService::new(TestWindow, TestAutostart);
        assert!(matches!(service.request(Request::Quit), Ok(Response::Quit)));
        let mut dispatcher = StaticDispatcher(
            service,
            DispatchOutcome {
                response: b"OK\n".to_vec(),
                quit_accepted: true,
            },
        );
        let gate = super::QuitCompletionGate::default();
        let mut signal = CountingSignal::default();
        let mut logs = Vec::new();

        let outcome = super::serve_one(
            &mut io,
            &mut dispatcher,
            &gate,
            &mut signal,
            &mut |message| logs.push(message.to_owned()),
        )
        .expect("accepted quit");

        assert_eq!(
            outcome,
            super::ServeOutcome {
                quit: true,
                quit_notified: true,
            }
        );
        assert_eq!(signal.0.load(Ordering::SeqCst), 1);
        assert_eq!(logs.len(), 2);
    }

    #[test]
    fn repeated_accepted_quit_completes_shutdown_exactly_once() {
        let gate = super::QuitCompletionGate::default();
        let mut signal = CountingSignal::default();
        let service = ApplicationService::new(TestWindow, TestAutostart);
        assert!(matches!(service.request(Request::Quit), Ok(Response::Quit)));
        let mut dispatcher = StaticDispatcher(
            service,
            DispatchOutcome {
                response: b"OK\n".to_vec(),
                quit_accepted: true,
            },
        );

        for _ in 0..3 {
            let mut io = ScriptedIo::accepted_quit();
            super::serve_one(&mut io, &mut dispatcher, &gate, &mut signal, &mut |_| {})
                .expect("accepted quit");
        }

        assert_eq!(signal.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn concurrent_successful_quit_notification_happens_once() {
        struct ConcurrentSignal {
            successes: Arc<AtomicUsize>,
        }
        impl super::QuitCompletionSignal for ConcurrentSignal {
            fn signal(&mut self) -> io::Result<()> {
                self.successes.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }

        let gate = Arc::new(super::QuitCompletionGate::default());
        let successes = Arc::new(AtomicUsize::new(0));
        let threads = (0..8)
            .map(|_| {
                let gate = Arc::clone(&gate);
                let successes = Arc::clone(&successes);
                std::thread::spawn(move || {
                    let mut dispatcher = StaticDispatcher(
                        ApplicationService::new(TestWindow, TestAutostart),
                        DispatchOutcome::rejected(),
                    );
                    assert!(matches!(
                        dispatcher.0.request(Request::Quit),
                        Ok(Response::Quit)
                    ));
                    let mut io = ScriptedIo::accepted_quit();
                    super::serve_one(
                        &mut io,
                        &mut dispatcher,
                        &gate,
                        &mut ConcurrentSignal {
                            successes: Arc::clone(&successes),
                        },
                        &mut |_| {},
                    )
                    .expect("accepted quit");
                })
            })
            .collect::<Vec<_>>();

        for thread in threads {
            thread.join().expect("quit thread");
        }
        assert_eq!(successes.load(Ordering::SeqCst), 1);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn real_serve_one_quit_write_failure_posts_one_completion() {
        let service = ApplicationService::new(TestWindow, TestAutostart);
        let reply = dispatch_bytes(&service, b"quit\n");
        let handle = MessageWindowHandle::synthetic(reply);
        let gate = super::QuitCompletionGate::default();
        let mut io = SyntheticIo::new(
            b"quit\n".to_vec(),
            Some(io::ErrorKind::BrokenPipe),
            None,
            None,
            None,
        );
        let mut dispatcher = &handle;

        let mut signal = NativeQuitSignal::new(&handle);
        io.allow_response_writes();
        let first = super::serve_one(&mut io, &mut dispatcher, &gate, &mut signal, &mut |_| {})
            .expect("accepted quit");
        io.reset_request(b"quit\n".to_vec());
        let second = super::serve_one(&mut io, &mut dispatcher, &gate, &mut signal, &mut |_| {})
            .expect("duplicate accepted quit");

        assert_eq!(
            first,
            super::ServeOutcome {
                quit: true,
                quit_notified: true,
            }
        );
        assert_eq!(
            second,
            super::ServeOutcome {
                quit: true,
                quit_notified: true,
            }
        );
        assert_eq!(handle.posted_completions(), 1);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn native_adapter_propagates_quit_when_notification_fails() {
        let service = ApplicationService::new(TestWindow, TestAutostart);
        let reply = dispatch_bytes(&service, b"quit\n");
        let handle = MessageWindowHandle::synthetic(reply);
        handle.fail_completion_posts();
        let gate = super::QuitCompletionGate::default();
        let mut io = SyntheticIo::new(b"quit\n".to_vec(), None, None, None, None);
        let mut dispatcher = &handle;

        let served = super::serve_one(
            &mut io,
            &mut dispatcher,
            &gate,
            &mut NativeQuitSignal::new(&handle),
            &mut |_| {},
        )
        .expect("accepted quit with notification fallback");

        assert_eq!(
            served,
            super::ServeOutcome {
                quit: true,
                quit_notified: false,
            }
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn failed_completion_post_records_runtime_exit_reason() {
        let service = ApplicationService::new(TestWindow, TestAutostart);
        let reply = dispatch_bytes(&service, b"quit\n");
        let handle = MessageWindowHandle::synthetic(reply);
        handle.fail_completion_posts();
        handle.fail_stop_loops();
        let gate = super::QuitCompletionGate::default();
        let mut io = SyntheticIo::new(b"quit\n".to_vec(), None, None, None, None);
        let mut dispatcher = &handle;
        let mut logs = Vec::new();

        let served = super::serve_one(
            &mut io,
            &mut dispatcher,
            &gate,
            &mut NativeQuitSignal::new(&handle),
            &mut |message| logs.push(message.to_owned()),
        )
        .expect("accepted quit with failed completion and stop posts");

        assert_eq!(
            served,
            super::ServeOutcome {
                quit: true,
                quit_notified: false,
            }
        );
        assert_eq!(
            handle.take_runtime_exit().map(|reason| reason.to_string()),
            Some("failed to post IPC write completion".into())
        );
        assert_eq!(logs.len(), 1);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn real_serve_one_routes_accepted_quit_completion_after_write() {
        let service = ApplicationService::new(TestWindow, TestAutostart);
        let reply = dispatch_bytes(&service, b"quit\n");
        let handle = MessageWindowHandle::synthetic(reply);
        let gate = super::QuitCompletionGate::default();
        let written = Arc::new(Mutex::new(Vec::new()));
        let mut io = SyntheticIo::new(
            b"quit\n".to_vec(),
            None,
            None,
            None,
            Some(Arc::clone(&written)),
        );
        let mut dispatcher = &handle;

        let served = super::serve_one(
            &mut io,
            &mut dispatcher,
            &gate,
            &mut NativeQuitSignal::new(&handle),
            &mut |_| {},
        )
        .expect("accepted quit");

        assert_eq!(
            served,
            super::ServeOutcome {
                quit: true,
                quit_notified: true,
            }
        );
        assert_eq!(*written.lock().expect("written response"), b"OK\n");
        assert_eq!(handle.posted_completions(), 1);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn real_serve_one_stops_loop_when_completion_notification_fails() {
        let service = ApplicationService::new(TestWindow, TestAutostart);
        let reply = dispatch_bytes(&service, b"quit\n");
        let handle = MessageWindowHandle::synthetic(reply);
        handle.fail_completion_posts();
        let gate = super::QuitCompletionGate::default();
        let mut io = SyntheticIo::new(b"quit\n".to_vec(), None, None, None, None);
        let mut dispatcher = &handle;
        let mut logs = Vec::new();
        let mut attempt = 0;

        let first = super::serve_one(
            &mut io,
            &mut dispatcher,
            &gate,
            &mut NativeQuitSignal::new(&handle),
            &mut |message| {
                attempt += 1;
                logs.push(message.to_owned())
            },
        )
        .expect("accepted quit with completion fallback");
        io.reset_request(b"quit\n".to_vec());
        let second = super::serve_one(
            &mut io,
            &mut dispatcher,
            &gate,
            &mut NativeQuitSignal::new(&handle),
            &mut |message| {
                attempt += 1;
                logs.push(message.to_owned())
            },
        )
        .expect("retry accepted quit");

        assert_eq!(
            first,
            super::ServeOutcome {
                quit: true,
                quit_notified: true,
            }
        );
        assert_eq!(
            second,
            super::ServeOutcome {
                quit: true,
                quit_notified: true,
            }
        );
        assert_eq!(handle.posted_completions(), 0);
        assert_eq!(attempt, 1);
        assert_eq!(
            logs,
            ["control-quit completion failed: synthetic completion post failed"]
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn main_loop_exit_acknowledgement_is_published_to_ipc_waiters() {
        let service = ApplicationService::new(TestWindow, TestAutostart);
        let reply = dispatch_bytes(&service, b"quit\n");
        let handle = MessageWindowHandle::synthetic(reply);
        let gate = super::QuitCompletionGate::default();
        let mut io = SyntheticIo::new(b"quit\n".to_vec(), None, None, None, None);
        let mut dispatcher = &handle;

        let thread_handle = handle.clone();
        let waiter = std::thread::spawn(move || {
            thread_handle.wait_for_main_loop_exit(std::time::Duration::from_millis(100))
        });

        let served = super::serve_one(
            &mut io,
            &mut dispatcher,
            &gate,
            &mut NativeQuitSignal::new(&handle),
            &mut |_| {},
        )
        .expect("accepted quit");

        assert!(served.quit);
        assert!(!waiter.join().expect("main-loop waiter"));
        handle.mark_main_loop_stopped_for_test();
        assert!(handle.wait_for_main_loop_exit(std::time::Duration::from_millis(100)));
    }

    #[test]
    fn control_lifecycle_keeps_serving_until_message_loop_exit_is_confirmed() {
        struct Lifecycle {
            outcomes: std::collections::VecDeque<io::Result<ServeOutcome>>,
            main_loop_stopped: bool,
            requests: Vec<String>,
            served: usize,
            stop_after_request: Arc<std::sync::atomic::AtomicBool>,
        }
        impl super::ControlLifecycle for Lifecycle {
            fn serve_one(&mut self) -> io::Result<ServeOutcome> {
                self.served += 1;
                self.outcomes
                    .pop_front()
                    .expect("scripted lifecycle outcome")
            }
            fn main_loop_stopped(&self) -> bool {
                self.main_loop_stopped
            }
            fn request_runtime_exit(&mut self, reason: &str) -> Result<(), String> {
                self.requests.push(reason.to_owned());
                self.stop_after_request.store(true, Ordering::SeqCst);
                self.main_loop_stopped = true;
                Ok(())
            }
            fn is_closed(&self) -> bool {
                false
            }
        }

        let lifecycle_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut lifecycle = Lifecycle {
            outcomes: [
                Ok(ServeOutcome {
                    quit: true,
                    quit_notified: false,
                }),
                Ok(ServeOutcome::default()),
            ]
            .into(),
            main_loop_stopped: false,
            requests: Vec::new(),
            served: 0,
            stop_after_request: Arc::clone(&lifecycle_stop),
        };
        let mut logs = Vec::new();
        let result = super::run_control_lifecycle(&mut lifecycle, &mut |message| {
            logs.push(message.to_owned())
        });

        assert!(result.is_ok());
        assert!(lifecycle_stop.load(Ordering::SeqCst));
        assert_eq!(lifecycle.served, 1);
        assert_eq!(logs.len(), 1);
        assert_eq!(lifecycle.requests.len(), 1);
    }

    #[test]
    fn control_lifecycle_retains_control_when_completion_and_wake_fail() {
        struct Lifecycle {
            outcomes: std::collections::VecDeque<io::Result<ServeOutcome>>,
            wake_attempts: usize,
            served: usize,
        }
        impl super::ControlLifecycle for Lifecycle {
            fn serve_one(&mut self) -> io::Result<ServeOutcome> {
                self.served += 1;
                self.outcomes
                    .pop_front()
                    .unwrap_or(Ok(ServeOutcome::default()))
            }
            fn main_loop_stopped(&self) -> bool {
                false
            }
            fn request_runtime_exit(&mut self, _reason: &str) -> Result<(), String> {
                self.wake_attempts += 1;
                Err("wake failed".into())
            }
            fn is_closed(&self) -> bool {
                self.served > 1
            }
        }

        let mut lifecycle = Lifecycle {
            outcomes: [Ok(ServeOutcome {
                quit: true,
                quit_notified: false,
            })]
            .into(),
            wake_attempts: 0,
            served: 0,
        };
        let mut logs = Vec::new();
        let result = super::run_control_lifecycle(&mut lifecycle, &mut |message| {
            logs.push(message.to_owned())
        });

        assert!(result.is_ok());
        assert_eq!(lifecycle.served, 2);
        assert_eq!(lifecycle.wake_attempts, 2);
        assert!(
            logs.iter()
                .any(|line| line.contains("keeping control-channel alive"))
        );
        assert_eq!(
            logs.iter()
                .filter(|line| line.contains("failed to wake"))
                .count(),
            2
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn malformed_quit_never_posts_ipc_write_completion() {
        let call = ApplicationService::new(TestWindow, TestAutostart);
        let outcome = dispatch_bytes(&call, b"quit\r\n");
        let handle = MessageWindowHandle::synthetic(outcome);
        let gate = super::QuitCompletionGate::default();
        let mut io = SyntheticIo::new(b"quit\r\n".to_vec(), None, None, None, None);
        let mut dispatcher = &handle;

        let served = super::serve_one(
            &mut io,
            &mut dispatcher,
            &gate,
            &mut NativeQuitSignal::new(&handle),
            &mut |_| {},
        )
        .expect("malformed quit");

        assert_eq!(served, super::ServeOutcome::default());
        assert_eq!(handle.posted_completions(), 0);
        assert!(!call.shutdown().requested());
    }

    #[test]
    fn accepted_quit_outcome_distinguishes_failed_notification() {
        struct FailingSignal;
        impl super::QuitCompletionSignal for FailingSignal {
            fn signal(&mut self) -> io::Result<()> {
                Err(io::Error::other("completion post failed"))
            }
        }

        let service = ApplicationService::new(TestWindow, TestAutostart);
        assert!(matches!(service.request(Request::Quit), Ok(Response::Quit)));
        let mut dispatcher = StaticDispatcher(
            service,
            DispatchOutcome {
                response: b"OK\n".to_vec(),
                quit_accepted: true,
            },
        );
        let gate = super::QuitCompletionGate::default();
        let mut io = ScriptedIo::accepted_quit();

        let served = super::serve_one(
            &mut io,
            &mut dispatcher,
            &gate,
            &mut FailingSignal,
            &mut |_| {},
        )
        .expect("accepted quit");

        assert_eq!(
            served,
            super::ServeOutcome {
                quit: true,
                quit_notified: false,
            }
        );
    }

    #[test]
    fn concurrent_accepted_quit_completes_shutdown_exactly_once() {
        let gate = Arc::new(super::QuitCompletionGate::default());
        let signal = Arc::new(AtomicUsize::new(0));
        let threads = (0..8)
            .map(|_| {
                let gate = Arc::clone(&gate);
                let signal = Arc::clone(&signal);
                std::thread::spawn(move || {
                    let mut dispatcher = StaticDispatcher(
                        ApplicationService::new(TestWindow, TestAutostart),
                        DispatchOutcome::rejected(),
                    );
                    assert!(matches!(
                        dispatcher.0.request(Request::Quit),
                        Ok(Response::Quit)
                    ));
                    let mut io = ScriptedIo::accepted_quit();
                    let mut completion = CountingSignal(signal);
                    super::serve_one(
                        &mut io,
                        &mut dispatcher,
                        &gate,
                        &mut completion,
                        &mut |_| {},
                    )
                    .expect("accepted quit");
                })
            })
            .collect::<Vec<_>>();

        for thread in threads {
            thread.join().expect("quit thread");
        }
        assert_eq!(signal.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn nonquit_response_failure_is_propagated_without_quit_completion() {
        let mut io = ScriptedIo {
            request: Some(b"pause\n".to_vec()),
            write_error: None,
            flush_error: Some(io::ErrorKind::BrokenPipe),
            disconnect_error: None,
            written: Vec::new(),
            attempts: Vec::new(),
        };
        let service = ApplicationService::new(TestWindow, TestAutostart);
        let mut dispatcher = StaticDispatcher(
            service,
            DispatchOutcome {
                response: b"OK\n".to_vec(),
                quit_accepted: false,
            },
        );
        let gate = super::QuitCompletionGate::default();
        let mut signal = CountingSignal::default();

        let error = super::serve_one(&mut io, &mut dispatcher, &gate, &mut signal, &mut |_| {})
            .expect_err("nonquit transport failure");

        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(signal.0.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn serve_one_propagates_nonquit_service_error_without_shutdown() {
        struct FailingAutostart;
        impl crate::effects::autostart::Autostart for FailingAutostart {
            fn status(&self) -> Result<bool, crate::effects::autostart::AutostartError> {
                Ok(false)
            }

            fn enable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
                Err(crate::effects::autostart::AutostartError::UnmanagedValue(
                    "registry denied".into(),
                ))
            }

            fn disable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
                Ok(())
            }
        }

        let service = ApplicationService::new(TestWindow, FailingAutostart);
        let mut dispatcher = StaticDispatcher(service, DispatchOutcome::rejected());
        let mut io = ScriptedIo {
            request: Some(b"autostart on\n".to_vec()),
            write_error: None,
            flush_error: None,
            disconnect_error: None,
            written: Vec::new(),
            attempts: Vec::new(),
        };
        let gate = super::QuitCompletionGate::default();
        let mut signal = CountingSignal::default();

        let served = super::serve_one(&mut io, &mut dispatcher, &gate, &mut signal, &mut |_| {})
            .expect("nonquit service error is a valid ERR response");

        assert_eq!(served, super::ServeOutcome::default());
        assert_eq!(io.written, b"ERR\n");
        assert_eq!(signal.0.load(Ordering::SeqCst), 0);
        assert!(!dispatcher.0.shutdown().requested());
    }

    #[test]
    fn accepted_quit_survives_response_completion_notification_failure() {
        #[derive(Default)]
        struct FailingSignal(Arc<AtomicUsize>);
        impl super::QuitCompletionSignal for FailingSignal {
            fn signal(&mut self) -> io::Result<()> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Err(io::Error::other("completion post failed"))
            }
        }

        let service = ApplicationService::new(TestWindow, TestAutostart);
        assert!(matches!(service.request(Request::Quit), Ok(Response::Quit)));
        let mut dispatcher = StaticDispatcher(
            service,
            DispatchOutcome {
                response: b"OK\n".to_vec(),
                quit_accepted: true,
            },
        );
        let gate = super::QuitCompletionGate::default();
        let attempts = Arc::new(AtomicUsize::new(0));
        let mut signal = FailingSignal(Arc::clone(&attempts));
        let mut io = ScriptedIo::accepted_quit();
        let mut logs = Vec::new();

        let outcome = super::serve_one(
            &mut io,
            &mut dispatcher,
            &gate,
            &mut signal,
            &mut |message| logs.push(message.to_owned()),
        )
        .expect("accepted quit");

        assert_eq!(
            outcome,
            super::ServeOutcome {
                quit: true,
                quit_notified: false,
            }
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(
            logs,
            ["control-quit completion failed: completion post failed"]
        );
    }

    #[test]
    fn failed_quit_completion_notification_can_be_retried() {
        struct FlakySignal {
            calls: Arc<AtomicUsize>,
            successes: Arc<AtomicUsize>,
            fail_next: bool,
        }
        impl super::QuitCompletionSignal for FlakySignal {
            fn signal(&mut self) -> io::Result<()> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                if self.fail_next {
                    self.fail_next = false;
                    Err(io::Error::other("completion post failed"))
                } else {
                    self.successes.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            }
        }

        let service = ApplicationService::new(TestWindow, TestAutostart);
        let mut dispatcher = StaticDispatcher(
            service,
            DispatchOutcome {
                response: b"OK\n".to_vec(),
                quit_accepted: true,
            },
        );
        let gate = super::QuitCompletionGate::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let successes = Arc::new(AtomicUsize::new(0));
        let mut signal = FlakySignal {
            calls: Arc::clone(&calls),
            successes: Arc::clone(&successes),
            fail_next: true,
        };

        let mut first_io = ScriptedIo::accepted_quit();
        let first = super::serve_one(
            &mut first_io,
            &mut dispatcher,
            &gate,
            &mut signal,
            &mut |_| {},
        )
        .expect("accepted quit with failed notification");
        let mut second_io = ScriptedIo::accepted_quit();
        let second = super::serve_one(
            &mut second_io,
            &mut dispatcher,
            &gate,
            &mut signal,
            &mut |_| {},
        )
        .expect("retry accepted quit notification");

        assert_eq!(
            first,
            super::ServeOutcome {
                quit: true,
                quit_notified: false,
            }
        );
        assert_eq!(
            second,
            super::ServeOutcome {
                quit: true,
                quit_notified: true,
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(successes.load(Ordering::SeqCst), 1);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn second_quit_notifies_after_prior_completion_post_failure() {
        let service = ApplicationService::new(TestWindow, TestAutostart);
        let reply = dispatch_bytes(&service, b"quit\n");
        let handle = MessageWindowHandle::synthetic(reply);
        handle.fail_completion_posts();
        let gate = super::QuitCompletionGate::default();
        let mut io = SyntheticIo::new(b"quit\n".to_vec(), None, None, None, None);
        let mut dispatcher = &handle;
        let mut signal = NativeQuitSignal::new(&handle);

        let first = super::serve_one(&mut io, &mut dispatcher, &gate, &mut signal, &mut |_| {})
            .expect("accepted quit with completion fallback");
        assert!(first.quit);
        assert!(!first.quit_notified);
        handle.allow_completion_posts();
        io.reset_request(b"quit\n".to_vec());
        let second = super::serve_one(&mut io, &mut dispatcher, &gate, &mut signal, &mut |_| {})
            .expect("retried accepted quit");
        assert!(second.quit);
        assert!(second.quit_notified);
        assert_eq!(handle.posted_completions(), 1);
    }

    #[test]
    fn malformed_request_never_signals_quit_completion() {
        let service = ApplicationService::new(TestWindow, TestAutostart);
        let outcome = dispatch_bytes(&service, b"quit\r\n");
        assert!(!service.shutdown().requested());
        let mut io = ScriptedIo {
            request: Some(b"quit\r\n".to_vec()),
            write_error: None,
            flush_error: None,
            disconnect_error: None,
            written: Vec::new(),
            attempts: Vec::new(),
        };
        let mut dispatcher = StaticDispatcher(service, outcome);
        let gate = super::QuitCompletionGate::default();
        let mut signal = CountingSignal::default();

        let served = super::serve_one(&mut io, &mut dispatcher, &gate, &mut signal, &mut |_| {})
            .expect("malformed request");

        assert_eq!(served, super::ServeOutcome::default());
        assert_eq!(signal.0.load(Ordering::SeqCst), 0);
        assert!(!dispatcher.0.shutdown().requested());
    }

    #[cfg(target_os = "windows")]
    struct PipeFixture {
        name: String,
    }

    #[cfg(target_os = "windows")]
    impl PipeFixture {
        fn create(label: &str) -> Self {
            Self {
                name: format!(
                    r"\\.\pipe\Local\wcenter-test-{label}-{}",
                    std::process::id()
                ),
            }
        }

        #[cfg(target_os = "windows")]
        fn server(&self) -> super::native::ControlServer {
            super::native::ControlServer::create(&self.name).expect("create test pipe")
        }

        #[cfg(target_os = "windows")]
        fn spawn_client(&self, request: Vec<u8>) -> std::sync::mpsc::Receiver<Vec<u8>> {
            use std::ptr;
            use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE};
            use windows_sys::Win32::Storage::FileSystem::{
                CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile,
            };
            use windows_sys::Win32::System::Pipes::{
                PIPE_READMODE_MESSAGE, SetNamedPipeHandleState,
            };

            let name = self.name.encode_utf16().chain([0]).collect::<Vec<_>>();
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let handle = unsafe {
                    CreateFileW(
                        name.as_ptr(),
                        GENERIC_READ | GENERIC_WRITE,
                        FILE_SHARE_READ | FILE_SHARE_WRITE,
                        ptr::null(),
                        OPEN_EXISTING,
                        0,
                        ptr::null_mut(),
                    )
                };
                assert!(
                    handle as isize != -1,
                    "connect pipe: {}",
                    std::io::Error::last_os_error()
                );
                let mode = PIPE_READMODE_MESSAGE;
                let configured =
                    unsafe { SetNamedPipeHandleState(handle, &mode, ptr::null(), ptr::null()) };
                assert_ne!(
                    configured,
                    0,
                    "message mode: {}",
                    std::io::Error::last_os_error()
                );
                let mut written = 0;
                let write = unsafe {
                    WriteFile(
                        handle,
                        request.as_ptr(),
                        request.len() as u32,
                        &mut written,
                        ptr::null_mut(),
                    )
                };
                assert_ne!(
                    write,
                    0,
                    "write request: {}",
                    std::io::Error::last_os_error()
                );
                let mut response = vec![0u8; 16];
                let mut read = 0;
                let read_ok = unsafe {
                    ReadFile(
                        handle,
                        response.as_mut_ptr(),
                        response.len() as u32,
                        &mut read,
                        ptr::null_mut(),
                    )
                };
                assert_ne!(
                    read_ok,
                    0,
                    "read response: {}",
                    std::io::Error::last_os_error()
                );
                response.truncate(read as usize);
                unsafe {
                    CloseHandle(handle);
                }
                let _ = sender.send(response);
            });
            receiver
        }
    }

    #[derive(Default)]
    struct TestWindow;

    impl WindowSystem for TestWindow {
        fn snapshot_current_window(
            &self,
        ) -> Result<Option<crate::system::CurrentWindow>, crate::system::SystemError> {
            unreachable!()
        }

        fn work_areas(
            &self,
        ) -> Result<crate::system::WorkAreaSnapshot, crate::system::SystemError> {
            unreachable!()
        }

        fn move_window_keep_size(
            &self,
            _: u32,
            _: crate::system::MoveTarget,
        ) -> Result<(), crate::system::SystemError> {
            unreachable!()
        }
    }

    #[derive(Default)]
    struct TestAutostart;

    impl crate::effects::autostart::Autostart for TestAutostart {
        fn status(&self) -> Result<bool, crate::effects::autostart::AutostartError> {
            Ok(false)
        }
        fn enable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
            Ok(())
        }
        fn disable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
            Ok(())
        }
    }

    #[test]
    fn wire_protocol_accepts_only_complete_control_requests() {
        assert_eq!(parse_request(b"pause\n"), Ok(ControlRequest::Pause));
        assert_eq!(parse_request(b"resume\n"), Ok(ControlRequest::Resume));
        assert_eq!(parse_request(b"status\n"), Ok(ControlRequest::Status));
        assert_eq!(parse_request(b"quit\n"), Ok(ControlRequest::Quit));
        assert_eq!(
            parse_request(b"autostart on\n"),
            Ok(ControlRequest::Autostart(
                crate::application::AutostartRequest::On
            ))
        );
        assert_eq!(
            parse_request(b"autostart off\n"),
            Ok(ControlRequest::Autostart(
                crate::application::AutostartRequest::Off
            ))
        );
        assert_eq!(
            parse_request(b"autostart status\n"),
            Ok(ControlRequest::Autostart(
                crate::application::AutostartRequest::Status
            ))
        );

        for malformed in [
            b"".as_slice(),
            b"pause",
            b"pause\r\n",
            b"pause\nquit\n",
            b"PAUSE\n",
            b"center\n",
            b"status\n\0",
        ] {
            assert_eq!(
                parse_request(malformed),
                Err(ControlProtocolError::Malformed)
            );
        }
    }

    #[test]
    fn each_wire_request_maps_once_to_the_shared_service_vocabulary() {
        assert_eq!(ControlRequest::Pause.service_request(), Request::Pause);
        assert_eq!(ControlRequest::Resume.service_request(), Request::Resume);
        assert_eq!(ControlRequest::Status.service_request(), Request::Status);
        assert_eq!(ControlRequest::Quit.service_request(), Request::Quit);
        assert_eq!(
            ControlRequest::Autostart(crate::application::AutostartRequest::Status)
                .service_request(),
            Request::Autostart(crate::application::AutostartRequest::Status)
        );
    }

    #[test]
    fn status_response_keeps_the_exact_three_line_contract() {
        for (state, label) in [(RunState::Active, "active"), (RunState::Paused, "paused")] {
            for (autostart, enabled) in [(false, "off"), (true, "on")] {
                assert_eq!(
                    format_response(Response::Status { state, autostart }),
                    Ok(format!(
                        "running ({label})\ntrigger: Ctrl+Alt+C\nautostart: {enabled}\n"
                    ))
                );
            }
        }
    }

    fn process_bytes<W: WindowSystem>(
        service: &crate::application::ApplicationService<W>,
        bytes: &[u8],
    ) -> Result<String, ControlError> {
        let request = parse_request(bytes).map_err(|_| ControlError::InvalidRequest)?;
        let response = service.request(request.service_request())?;
        format_response(response).map_err(|_| ControlError::InvalidRequest)
    }

    #[test]
    fn malformed_request_is_rejected_without_changing_service_state() {
        use crate::application::{ApplicationService, Rect};
        use crate::effects::autostart::{Autostart, AutostartError};
        use crate::system::{
            CurrentWindow, MoveTarget, SystemError, WindowSystem, WorkAreaCandidate,
            WorkAreaSnapshot, WorkAreaSource,
        };

        struct Window;
        impl WindowSystem for Window {
            fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError> {
                unreachable!()
            }

            fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError> {
                let _ = WorkAreaSnapshot {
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
                };
                unreachable!()
            }

            fn move_window_keep_size(
                &self,
                _window: u32,
                _target: MoveTarget,
            ) -> Result<(), SystemError> {
                unreachable!()
            }
        }

        struct AutostartState;
        impl Autostart for AutostartState {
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

        let service = ApplicationService::new(Window, AutostartState);
        assert_eq!(
            process_bytes(&service, b"pause\n").expect("valid pause"),
            ""
        );
        assert_eq!(service.state(), RunState::Paused);
        assert!(matches!(
            process_bytes(&service, b"pause\r\n"),
            Err(ControlError::InvalidRequest)
        ));
        assert_eq!(service.state(), RunState::Paused);
        assert!(!service.shutdown().requested());
    }

    #[test]
    fn names_are_sid_and_session_scoped_in_the_local_namespace() {
        let first = instance_names("S-1-5-21-100-200-300-1001", 2).expect("valid names");
        let other_user = instance_names("S-1-5-21-100-200-300-1002", 2).expect("valid names");
        let other_session = instance_names("S-1-5-21-100-200-300-1001", 3).expect("valid names");

        assert_eq!(
            first.singleton,
            r"Local\wcenter.S-1-5-21-100-200-300-1001.session-2.mutex"
        );
        assert_eq!(
            first.pipe,
            r"\\.\pipe\Local\wcenter.S-1-5-21-100-200-300-1001.session-2.control"
        );
        assert_ne!(first, other_user);
        assert_ne!(first, other_session);
        assert!(!first.singleton.starts_with(r"Global\"));
        assert!(first.singleton.contains("S-1-5-21-100-200-300-1001"));
        assert!(first.pipe.contains(r"\pipe\Local\"));
        assert!(first.pipe.contains("session-2"));
        let isolated =
            instance_names_with_suffix("S-1-5-21-1", 1, Some("test-42")).expect("test names");
        assert_eq!(
            isolated.pipe,
            r"\\.\pipe\Local\wcenter.S-1-5-21-1.session-1.test-42.control"
        );
        let production =
            production_instance_names("S-1-5-21-100-200-300-1001", 2).expect("production names");
        assert_eq!(
            production.singleton,
            r"Local\wcenter.S-1-5-21-100-200-300-1001.session-2.prod.mutex"
        );
        assert_eq!(
            production.pipe,
            r"\\.\pipe\Local\wcenter.S-1-5-21-100-200-300-1001.session-2.prod.control"
        );
        assert_eq!(
            instance_names_for_runtime_suffix("S-1-5-21-100-200-300-1001", 2, None)
                .expect("runtime production names"),
            production
        );
        assert_eq!(
            runtime_instance_names("S-1-5-21-100-200-300-1001", 2, None).expect("runtime names"),
            production
        );
        assert_eq!(
            super::user_only_sddl("S-1-5-21-100-200-300-1001"),
            Ok("D:P(A;;GA;;;S-1-5-21-100-200-300-1001)".into())
        );
    }

    struct HoldingSingleton {
        held: AtomicBool,
        acquires: AtomicUsize,
    }

    #[derive(Debug, Eq, PartialEq)]
    struct Held;

    impl SingletonEffect for HoldingSingleton {
        type Guard = Held;

        fn acquire(&self, name: &str) -> io::Result<SingletonAcquisition<Self::Guard>> {
            assert!(name.starts_with(r"Local\"));
            self.acquires.fetch_add(1, Ordering::SeqCst);
            if self.held.swap(true, Ordering::SeqCst) {
                Ok(SingletonAcquisition::AlreadyRunning)
            } else {
                Ok(SingletonAcquisition::Acquired(Held))
            }
        }
    }

    #[test]
    fn duplicate_start_does_not_initialize_a_second_resident() {
        let singleton = HoldingSingleton {
            held: AtomicBool::new(false),
            acquires: AtomicUsize::new(0),
        };
        let names = instance_names("S-1-5-21-1", 1).expect("valid names");
        let starts = AtomicUsize::new(0);

        let first = start_with_instance::<_, _, _, ()>(&singleton, &names, || {
            starts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        assert!(matches!(first, Ok(StartOutcome::Started { .. })));
        assert_eq!(starts.load(Ordering::SeqCst), 1);

        let duplicate = start_with_instance::<_, _, _, ()>(&singleton, &names, || {
            starts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        assert!(matches!(duplicate, Ok(StartOutcome::AlreadyRunning)));
        assert_eq!(starts.load(Ordering::SeqCst), 1);
    }

    struct MemoryTransport {
        calls: Mutex<Vec<(String, Vec<u8>)>>,
        response: io::Result<Vec<u8>>,
    }

    impl ControlTransport for MemoryTransport {
        fn call(&self, pipe_name: &str, request: &[u8]) -> io::Result<Vec<u8>> {
            self.calls
                .lock()
                .expect("transport calls")
                .push((pipe_name.into(), request.to_vec()));
            match &self.response {
                Ok(response) => Ok(response.clone()),
                Err(error) => Err(error.raw_os_error().map_or_else(
                    || io::Error::new(error.kind(), error.to_string()),
                    io::Error::from_raw_os_error,
                )),
            }
        }
    }

    #[test]
    fn no_reachable_instance_is_failure_and_only_calls_the_control_pipe() {
        let transport = MemoryTransport {
            calls: Mutex::default(),
            response: Err(io::Error::from_raw_os_error(2)),
        };
        let names = instance_names("S-1-5-21-1", 1).expect("valid names");

        for request in [
            ControlRequest::Pause,
            ControlRequest::Resume,
            ControlRequest::Status,
            ControlRequest::Quit,
        ] {
            assert!(matches!(
                request_with(&transport, &names, request),
                Err(ControlClientError::DaemonUnavailable)
            ));
        }
        assert_eq!(
            *transport.calls.lock().expect("transport calls"),
            [
                (names.pipe.clone(), b"pause\n".to_vec()),
                (names.pipe.clone(), b"resume\n".to_vec()),
                (names.pipe.clone(), b"status\n".to_vec()),
                (names.pipe.clone(), b"quit\n".to_vec()),
            ]
        );
    }

    #[test]
    fn control_client_preserves_the_three_line_status_response() {
        let transport = MemoryTransport {
            calls: Mutex::default(),
            response: Ok(b"OK\nrunning (paused)\ntrigger: Ctrl+Alt+C\nautostart: off\n".to_vec()),
        };
        let names = instance_names("S-1-5-21-1", 1).expect("valid names");
        assert_eq!(
            request_with(&transport, &names, ControlRequest::Status).expect("status"),
            "running (paused)\ntrigger: Ctrl+Alt+C\nautostart: off\n"
        );
    }

    #[test]
    fn control_client_reports_daemon_operation_failure() {
        let transport = MemoryTransport {
            calls: Mutex::default(),
            response: Ok(b"ERR\n".to_vec()),
        };
        let names = instance_names("S-1-5-21-1", 1).expect("valid names");

        assert_eq!(
            request_with(
                &transport,
                &names,
                ControlRequest::Autostart(crate::application::AutostartRequest::On),
            ),
            Err(ControlClientError::OperationFailed)
        );
        assert_eq!(
            decode_response(b"ERR\nstatus failed\n"),
            Err(ControlClientError::InvalidResponse)
        );
    }

    #[test]
    fn nonquit_service_error_is_returned_as_err_and_surfaced_by_the_client() {
        struct FailingAutostart;
        impl crate::effects::autostart::Autostart for FailingAutostart {
            fn status(&self) -> Result<bool, crate::effects::autostart::AutostartError> {
                Ok(false)
            }

            fn enable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
                Err(crate::effects::autostart::AutostartError::UnmanagedValue(
                    "registry denied".into(),
                ))
            }

            fn disable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
                Ok(())
            }
        }

        let service = ApplicationService::new(TestWindow, FailingAutostart);
        let outcome = dispatch_bytes(&service, b"autostart on\n");
        assert_eq!(outcome.response, b"ERR\n");
        assert!(!outcome.quit_accepted);
        assert!(!service.shutdown().requested());

        let transport = MemoryTransport {
            calls: Mutex::default(),
            response: Ok(outcome.response),
        };
        let names = instance_names("S-1-5-21-1", 1).expect("valid names");
        assert_eq!(
            request_with(
                &transport,
                &names,
                ControlRequest::Autostart(crate::application::AutostartRequest::On),
            ),
            Err(ControlClientError::OperationFailed)
        );
    }

    #[test]
    fn malformed_wire_data_is_rejected_before_dispatch() {
        let dispatched = Arc::new(AtomicUsize::new(0));
        for malformed in [b"".as_slice(), b"pause\r\n", b"status\nquit\n"] {
            let response = handle_request_bytes(malformed, |_| {
                dispatched.fetch_add(1, Ordering::SeqCst);
                Ok(String::new())
            });
            assert_eq!(response, b"ERR\n");
        }
        assert_eq!(dispatched.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn controls_never_fall_back_to_resident_startup_or_request_centering() {
        for request in [
            ControlRequest::Pause,
            ControlRequest::Resume,
            ControlRequest::Status,
            ControlRequest::Quit,
        ] {
            assert_ne!(request.service_request(), Request::Trigger);
            assert_ne!(
                request.service_request(),
                Request::Autostart(crate::application::AutostartRequest::On)
            );
        }
    }

    #[test]
    fn malformed_request_after_a_valid_request_does_not_stop_the_server() {
        struct Window;
        impl WindowSystem for Window {
            fn snapshot_current_window(
                &self,
            ) -> Result<Option<crate::system::CurrentWindow>, crate::system::SystemError>
            {
                unreachable!()
            }
            fn work_areas(
                &self,
            ) -> Result<crate::system::WorkAreaSnapshot, crate::system::SystemError> {
                unreachable!()
            }
            fn move_window_keep_size(
                &self,
                _: u32,
                _: crate::system::MoveTarget,
            ) -> Result<(), crate::system::SystemError> {
                unreachable!()
            }
        }
        struct AutostartState;
        impl crate::effects::autostart::Autostart for AutostartState {
            fn status(&self) -> Result<bool, crate::effects::autostart::AutostartError> {
                Ok(false)
            }
            fn enable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
                Ok(())
            }
            fn disable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
                Ok(())
            }
        }
        let service = crate::application::ApplicationService::new(Window, AutostartState);
        assert_eq!(dispatch_bytes(&service, b"pause\n").response, b"OK\n");
        assert_eq!(dispatch_bytes(&service, b"pause\r\n").response, b"ERR\n");
        assert_eq!(
            dispatch_bytes(&service, b"status\n").response,
            b"OK\nrunning (paused)\ntrigger: Ctrl+Alt+C\nautostart: off\n"
        );
    }

    #[test]
    fn autostart_wire_controls_use_the_service_and_preserve_state() {
        let service =
            crate::application::ApplicationService::new(TestWindow, ToggleAutostart::default());
        assert_eq!(
            dispatch_bytes(&service, b"autostart status\n").response,
            b"OK\nautostart: off\n"
        );
        assert_eq!(
            dispatch_bytes(&service, b"autostart on\n").response,
            b"OK\nautostart: on\n"
        );
        assert_eq!(
            dispatch_bytes(&service, b"autostart status\n").response,
            b"OK\nautostart: on\n"
        );
        assert_eq!(
            dispatch_bytes(&service, b"autostart off\n").response,
            b"OK\nautostart: off\n"
        );
        assert_eq!(service.state(), RunState::Active);
        assert!(!service.shutdown().requested());
    }

    #[derive(Default)]
    struct ToggleAutostart {
        enabled: std::sync::atomic::AtomicBool,
    }

    impl crate::effects::autostart::Autostart for ToggleAutostart {
        fn status(&self) -> Result<bool, crate::effects::autostart::AutostartError> {
            Ok(self.enabled.load(Ordering::SeqCst))
        }
        fn enable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
            self.enabled.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn disable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
            self.enabled.store(false, Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn malformed_utf8_and_overlong_frames_are_rejected_without_state_change() {
        let service = crate::application::ApplicationService::new(TestWindow, TestAutostart);
        assert_eq!(dispatch_bytes(&service, b"pause\n").response, b"OK\n");

        for malformed in [
            b"\xFF\n".as_slice(),
            b"status\n\xFF".as_slice(),
            vec![b'x'; MAX_REQUEST_BYTES + 1].as_slice(),
        ] {
            let outcome = dispatch_bytes(&service, malformed);
            assert_eq!(outcome.response, b"ERR\n");
            assert!(!outcome.quit_accepted);
            assert_eq!(service.state(), RunState::Paused);
            assert!(!service.shutdown().requested());
        }
        assert_eq!(
            dispatch_bytes(&service, b"status\n").response,
            b"OK\nrunning (paused)\ntrigger: Ctrl+Alt+C\nautostart: off\n"
        );
    }
}
