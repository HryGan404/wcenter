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

pub fn instance_names(sid: &str, session_id: u32) -> Result<InstanceNames, NamingError> {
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
    Ok(InstanceNames {
        singleton: format!(r"Local\wcenter.{sid}.session-{session_id}.mutex"),
        pipe: format!(r"\\.\pipe\Local\wcenter.{sid}.session-{session_id}.control"),
    })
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
            Self::Quit => Request::Quit,
        }
    }

    pub const fn wire(self) -> &'static [u8] {
        match self {
            Self::Pause => b"pause\n",
            Self::Resume => b"resume\n",
            Self::Status => b"status\n",
            Self::Quit => b"quit\n",
        }
    }
}

pub fn format_response(response: Response) -> Result<String, ControlProtocolError> {
    match response {
        Response::Paused | Response::Resumed | Response::Quit => Ok(String::new()),
        Response::Status { state, autostart } => Ok(cli::format_status(
            match state {
                RunState::Active => "active",
                RunState::Paused => "paused",
            },
            autostart,
        )),
        Response::Autostart(_) | Response::Centered(_) | Response::Skipped(_) => {
            Err(ControlProtocolError::Malformed)
        }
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
    let Some(payload) = bytes.strip_prefix(OK_PREFIX) else {
        return Err(ControlClientError::InvalidResponse);
    };
    String::from_utf8(payload.to_vec()).map_err(|_| ControlClientError::InvalidResponse)
}

pub fn handle_request_bytes<F>(bytes: &[u8], mut dispatch: F) -> Vec<u8>
where
    F: FnMut(ControlRequest) -> Result<String, ControlError>,
{
    if bytes.len() > MAX_REQUEST_BYTES {
        return encode_response(Err(ControlError::InvalidRequest));
    }
    let response = match parse_request(bytes) {
        Ok(request) => dispatch(request),
        Err(_) => Err(ControlError::InvalidRequest),
    };
    encode_response(
        response
            .as_deref()
            .map_err(|_| ControlError::InvalidRequest),
    )
}

pub fn handle_complete_request_bytes<F>(bytes: &[u8], mut dispatch: F) -> Vec<u8>
where
    F: FnMut(ControlRequest) -> Result<String, ControlError>,
{
    let request = match parse_request(bytes) {
        Ok(request) if bytes.len() <= MAX_REQUEST_BYTES => request,
        _ => return encode_response(Err(ControlError::InvalidRequest)),
    };
    encode_response(
        dispatch(request)
            .as_deref()
            .map_err(|_| ControlError::InvalidRequest),
    )
}

pub fn dispatch_bytes<W: WindowSystem>(service: &ApplicationService<W>, bytes: &[u8]) -> Vec<u8> {
    handle_complete_request_bytes(bytes, |request| {
        let response = service.request(request.service_request())?;
        format_response(response).map_err(|_| ControlError::InvalidRequest)
    })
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

#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Debug, Default)]
pub struct CloseGateProbe {
    events: std::sync::Arc<std::sync::Mutex<Vec<&'static str>>>,
}

#[cfg(any(target_os = "windows", test))]
impl CloseGateProbe {
    pub fn events(&self) -> Vec<&'static str> {
        self.events.lock().expect("close gate probe").clone()
    }
}

#[cfg(any(target_os = "windows", test))]
impl crate::windows::runtime::CleanupStep for CloseGateProbe {
    fn run(&mut self) -> std::io::Result<()> {
        self.events.lock().expect("close gate probe").push("ipc");
        Ok(())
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
        CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_ALREADY_EXISTS,
        ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_PIPE_BUSY,
        ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{TOKEN_QUERY, TOKEN_USER, TokenUser};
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
        CloseGate, ControlTransport, InstanceNames, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
        SingletonAcquisition, SingletonEffect, instance_names,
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

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain([0]).collect()
    }

    fn last_error() -> io::Error {
        io::Error::last_os_error()
    }

    pub fn native_instance_names() -> io::Result<InstanceNames> {
        let sid = current_user_sid()?;
        // SAFETY: no pointer arguments are involved.
        let process = unsafe { GetCurrentProcessId() };
        let mut session = 0;
        // SAFETY: `session` points to writable storage.
        if unsafe { ProcessIdToSessionId(process, &mut session) } == 0 {
            return Err(last_error());
        }
        instance_names(&sid, session)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
    }

    fn current_user_sid() -> io::Result<String> {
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
            // SAFETY: `name` is NUL-terminated UTF-16.
            let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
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
            unsafe {
                windows_sys::Win32::System::Pipes::SetNamedPipeHandleState(
                    handle.0,
                    &mode,
                    ptr::null(),
                    ptr::null(),
                );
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
                return Err(last_error());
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
                    ptr::null(),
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
            if unsafe { ConnectNamedPipe(self.handle.0, &mut overlapped) } == 0 {
                let error = last_error();
                match error.raw_os_error().map(|code| code as u32) {
                    Some(ERROR_PIPE_CONNECTED) => return Ok(true),
                    Some(ERROR_IO_PENDING) => {}
                    _ => return Err(error),
                }
            }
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
                if stop.try_recv().is_ok() {
                    return Ok(false);
                }
                if std::time::Instant::now() >= deadline {
                    return Ok(false);
                }
            }
            let mut transferred = 0;
            // SAFETY: `overlapped` initialized this operation.
            if unsafe { GetOverlappedResult(self.handle.0, &overlapped, &mut transferred, 0) } == 0
            {
                return Err(last_error());
            }
            Ok(true)
        }

        fn duplicate_handle(&self) -> io::Result<OwnedHandle> {
            let process = unsafe { GetCurrentProcess() };
            let mut duplicate = ptr::null_mut();
            // SAFETY: both process pseudo-handles are valid and the output is writable.
            if unsafe {
                DuplicateHandle(
                    process,
                    self.handle.0,
                    process,
                    &mut duplicate,
                    0,
                    0,
                    DUPLICATE_SAME_ACCESS,
                )
            } == 0
            {
                return Err(last_error());
            }
            Ok(OwnedHandle(duplicate))
        }
    }

    pub struct IpcThread {
        gate: Arc<CloseGate>,
        cancel: OwnedHandle,
        join: Option<std::thread::JoinHandle<()>>,
    }

    impl IpcThread {
        pub fn start(pipe_name: String, handle: MessageWindowHandle) -> io::Result<Self> {
            let mut server = ControlServer::create(&pipe_name)?;
            let cancel = server.duplicate_handle()?;
            let gate = Arc::new(CloseGate::default());
            let server_gate = Arc::clone(&gate);
            let (visible, visibility) = mpsc::channel();
            let join = std::thread::spawn(move || {
                let stop = server_gate.subscribe();
                let _ = visible.send(());
                loop {
                    if server_gate.is_closed() {
                        break;
                    }
                    if let Err(error) = serve_one(&mut server, &handle, &stop) {
                        if error.kind() == io::ErrorKind::TimedOut {
                            let _ = server.discard_current_instance();
                            continue;
                        }
                        break;
                    }
                }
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
                cancel,
                join: Some(join),
            })
        }

        pub fn stop(&mut self) -> io::Result<()> {
            self.gate.close();
            let mut cancel_error = None;
            // SAFETY: `cancel` duplicates the live server handle. CancelIoEx
            // wakes ConnectNamedPipe or ReadFile so joining cannot wait forever.
            if unsafe { CancelIoEx(self.cancel.0, ptr::null()) } == 0 {
                let error = last_error();
                if error.raw_os_error()
                    != Some(windows_sys::Win32::Foundation::ERROR_NOT_FOUND as i32)
                {
                    cancel_error = Some(error);
                }
            }
            let join_error = if let Some(join) = self.join.take() {
                join.join()
                    .err()
                    .map(|_| io::Error::other("the Windows control-channel thread panicked"))
            } else {
                None
            };
            cancel_error.or(join_error).map_or(Ok(()), Err)
        }
    }

    impl crate::windows::runtime::CleanupStep for std::sync::Mutex<IpcThread> {
        fn run(&mut self) -> io::Result<()> {
            self.get_mut()
                .map_err(|_| io::Error::other("the IPC thread mutex is poisoned"))?
                .stop()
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

    fn serve_one(
        server: &mut ControlServer,
        handle: &MessageWindowHandle,
        stop: &mpsc::Receiver<()>,
    ) -> io::Result<()> {
        match server.connect(stop) {
            Ok(connected) if connected => {}
            Ok(_) => return Err(io::Error::new(io::ErrorKind::TimedOut, "pipe stopped")),
            Err(error) => return Err(error),
        }
        let mut bytes = vec![0u8; MAX_REQUEST_BYTES + 1];
        let mut read = 0;
        if let Err(error) = overlapped_io(
            server.handle.0,
            |event, bytes_read| {
                // SAFETY: server owns the connected handle and `bytes` is writable.
                unsafe {
                    ReadFile(
                        server.handle.0,
                        bytes.as_mut_ptr(),
                        bytes.len() as u32,
                        bytes_read,
                        event,
                    )
                }
            },
            &mut read,
        ) {
            let _ = server.discard_current_instance();
            if error.raw_os_error() == Some(ERROR_MORE_DATA as i32) {
                let response = super::encode_response(Err(super::ControlError::InvalidRequest));
                let mut written = 0;
                let _ = overlapped_io(
                    server.handle.0,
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
                );
                return server.discard_current_instance();
            }
            if error.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
                return Ok(());
            }
            return Err(error);
        }
        bytes.truncate(read as usize);
        if read as usize > MAX_REQUEST_BYTES {
            let response = super::encode_response(Err(super::ControlError::InvalidRequest));
            let mut written = 0;
            let _ = overlapped_io(
                server.handle.0,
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
            );
            return server.discard_current_instance();
        }
        let (reply, response) = mpsc::channel();
        let response = if handle.post_bytes(bytes, reply).is_ok() {
            response.recv_timeout(CONTROL_TIMEOUT).unwrap_or_else(|_| {
                super::encode_response(Err(super::ControlError::InvalidRequest))
            })
        } else {
            super::encode_response(Err(super::ControlError::InvalidRequest))
        };
        let mut written = 0;
        let write_error = overlapped_io(
            server.handle.0,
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
        .err();
        let disconnect_error = server.discard_current_instance().err();
        write_error.or(disconnect_error).map_or(Ok(()), Err)
    }

    fn overlapped_io<F>(handle: HANDLE, start: F, transferred: &mut u32) -> io::Result<()>
    where
        F: FnOnce(*mut OVERLAPPED, *mut u32) -> i32,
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
            // SAFETY: `event` remains alive for this wait.
            if unsafe { WaitForSingleObject(event.0, PIPE_TIMEOUT_MS) } != WAIT_OBJECT_0 {
                return Err(last_error());
            }
        }
        // SAFETY: `overlapped` initialized this operation.
        if unsafe { GetOverlappedResult(handle, &overlapped, transferred, 0) } == 0 {
            return Err(last_error());
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
pub use native::{IpcThread, NamedPipeTransport, NativeSingleton, native_instance_names};

pub fn request<T: ControlTransport>(
    transport: &T,
    names: &InstanceNames,
    request: ControlRequest,
) -> Result<String, ControlClientError> {
    request_with(transport, names, request)
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::system::WindowSystem;

    #[test]
    fn wire_protocol_accepts_only_four_complete_control_requests() {
        assert_eq!(parse_request(b"pause\n"), Ok(ControlRequest::Pause));
        assert_eq!(parse_request(b"resume\n"), Ok(ControlRequest::Resume));
        assert_eq!(parse_request(b"status\n"), Ok(ControlRequest::Status));
        assert_eq!(parse_request(b"quit\n"), Ok(ControlRequest::Quit));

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
        assert_eq!(dispatch_bytes(&service, b"pause\n"), b"OK\n");
        assert_eq!(dispatch_bytes(&service, b"pause\r\n"), b"ERR\n");
        assert_eq!(
            dispatch_bytes(&service, b"status\n"),
            b"OK\nrunning (paused)\ntrigger: Ctrl+Alt+C\nautostart: off\n"
        );
    }
}
