//! Fixed Windows Trigger registration and message-loop event classification.

#[cfg(target_os = "windows")]
use std::sync::{Arc, Mutex};

pub const TRIGGER_ID: i32 = 0x5743;
pub const TRIGGER_CONFLICT_MESSAGE: &str =
    "failed to register Ctrl+Alt+C (the shortcut may already be in use)";

#[derive(Debug, PartialEq)]
pub enum HotkeyStartupError {
    Conflict,
    Other(String),
}

#[cfg(target_os = "windows")]
#[derive(Debug)]
pub enum RuntimeExitReason {
    CompletionPostFailed(String),
}

#[cfg(target_os = "windows")]
impl std::fmt::Display for RuntimeExitReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CompletionPostFailed(error) => {
                write!(formatter, "{error}")
            }
        }
    }
}

impl std::fmt::Display for HotkeyStartupError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict => formatter.write_str(TRIGGER_CONFLICT_MESSAGE),
            Self::Other(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for HotkeyStartupError {}

#[cfg(target_os = "windows")]
/// Registers the fixed Trigger on a live message-only window.
///
/// # Safety
///
/// `window` must identify a live message-only window owned by the calling
/// thread, and that window must remain alive until the returned registration is
/// released.
pub unsafe fn register(
    window: MessageWindowHandle,
) -> Result<HotkeyRegistration, HotkeyStartupError> {
    use windows_sys::Win32::Foundation::ERROR_HOTKEY_ALREADY_REGISTERED;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, VK_C,
    };

    const MODIFIERS: u32 = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
    let hwnd = window.hwnd()?;
    // SAFETY: the message-only HWND is alive on the thread entering its loop.
    let result = unsafe { RegisterHotKey(hwnd, TRIGGER_ID, MODIFIERS, VK_C as u32) };
    if result == 0 {
        let error = std::io::Error::last_os_error();
        let code = error.raw_os_error().map(|code| code as u32);
        if code == Some(ERROR_HOTKEY_ALREADY_REGISTERED) {
            return Err(HotkeyStartupError::Conflict);
        }
        return Err(HotkeyStartupError::Other(format!(
            "failed to register Ctrl+Alt+C with MOD_NOREPEAT: {error}"
        )));
    }
    Ok(HotkeyRegistration {
        hwnd,
        registered: true,
    })
}

pub struct HotkeyRegistration {
    #[cfg(target_os = "windows")]
    hwnd: windows_sys::Win32::Foundation::HWND,
    registered: bool,
}

#[cfg(test)]
impl HotkeyRegistration {
    pub(crate) fn synthetic(registered: bool) -> Self {
        Self {
            #[cfg(target_os = "windows")]
            hwnd: std::ptr::null_mut(),
            registered,
        }
    }

    pub(crate) fn is_registered(&self) -> bool {
        self.registered
    }
}

impl HotkeyRegistration {
    pub fn release(&mut self) {
        let _ = self.try_release();
    }

    pub fn try_release(&mut self) -> std::io::Result<()> {
        if !self.registered {
            return Ok(());
        }
        let result = self.unregister();
        self.registered = false;
        result
    }

    #[cfg(not(target_os = "windows"))]
    fn unregister(&self) -> std::io::Result<()> {
        Ok(())
    }

    #[cfg(target_os = "windows")]
    fn unregister(&self) -> std::io::Result<()> {
        // SAFETY: this registration is released at most once by this owner.
        let released = unsafe {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey(self.hwnd, TRIGGER_ID)
        };
        if released == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl crate::platforms::windows::runtime::CleanupStep for HotkeyRegistration {
    fn run(&mut self) -> std::io::Result<()> {
        self.try_release()
    }
}

impl Drop for HotkeyRegistration {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(target_os = "windows")]
pub struct MessageWindow {
    hwnd: windows_sys::Win32::Foundation::HWND,
    class_name: Vec<u16>,
    control: MessageWindowControl,
}

#[cfg(target_os = "windows")]
#[derive(Clone)]
pub struct MessageWindowHandle {
    control: MessageWindowControl,
    #[cfg(test)]
    test_hook: Option<std::sync::Arc<TestMessageWindowHook>>,
}

#[cfg(test)]
#[derive(Debug, Default)]
pub struct TestMessageWindowHook {
    pub reply: std::sync::Mutex<Option<crate::platforms::windows::control::DispatchOutcome>>,
    pub posted_completions: std::sync::atomic::AtomicUsize,
    pub completion_error: std::sync::atomic::AtomicBool,
    pub stop_error: std::sync::atomic::AtomicBool,
    pub stopped_loops: std::sync::atomic::AtomicUsize,
}

#[cfg(target_os = "windows")]
type MessageWindowControl = Arc<Mutex<MessageWindowControlState>>;

#[cfg(target_os = "windows")]
struct MessageWindowControlState {
    hwnd: usize,
    alive: bool,
    main_thread_id: u32,
    runtime_exit: Arc<std::sync::Mutex<Option<RuntimeExitReason>>>,
    loop_stopped: Arc<std::sync::Condvar>,
    main_loop_stopped: bool,
}

#[cfg(target_os = "windows")]
impl MessageWindow {
    pub fn create_with_suffix(suffix: &str) -> Result<Self, HotkeyStartupError> {
        use std::ptr;

        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, HWND_MESSAGE, WNDCLASSW,
        };

        unsafe extern "system" fn window_proc(
            hwnd: windows_sys::Win32::Foundation::HWND,
            message: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize {
            if message == windows_sys::Win32::UI::WindowsAndMessaging::WM_DESTROY {
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
                }
                return 0;
            }
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(
                    hwnd, message, wparam, lparam,
                )
            }
        }

        let class_name = format!("wcenter-message-window-{suffix}\0")
            .encode_utf16()
            .collect::<Vec<_>>();
        // SAFETY: null requests the current executable's module handle.
        let instance = unsafe { GetModuleHandleW(ptr::null()) };
        if instance.is_null() {
            return Err(HotkeyStartupError::Other(format!(
                "failed to read the wcenter module handle: {}",
                std::io::Error::last_os_error()
            )));
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class_name.as_ptr(),
            ..Default::default()
        };
        static CLASS: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
        CLASS
            .get_or_init(|| {
                // SAFETY: the class name is a static copy in the executing image
                // and the callback is a valid process-wide WNDPROC.
                if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::RegisterClassW(&class) }
                    == 0
                {
                    let error = std::io::Error::last_os_error();
                    if error.raw_os_error()
                        != Some(windows_sys::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS as i32)
                    {
                        return Err(format!(
                            "failed to register the wcenter message window class: {error}"
                        ));
                    }
                }
                Ok(())
            })
            .clone()
            .map_err(HotkeyStartupError::Other)?;
        // SAFETY: this creates a message-only hidden window on the current
        // thread, with no visible desktop surface.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                ptr::null_mut(),
                instance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(HotkeyStartupError::Other(format!(
                "failed to create the wcenter message-only window: {}",
                std::io::Error::last_os_error()
            )));
        }
        // SAFETY: this identifies the thread that will own the message loop.
        let main_thread_id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        Ok(Self {
            hwnd,
            class_name,
            control: Arc::new(Mutex::new(MessageWindowControlState {
                hwnd: hwnd as usize,
                alive: true,
                main_thread_id,
                runtime_exit: Arc::default(),
                loop_stopped: Arc::new(std::sync::Condvar::new()),
                main_loop_stopped: false,
            })),
        })
    }

    pub fn handle(&self) -> MessageWindowHandle {
        MessageWindowHandle {
            control: Arc::clone(&self.control),
            #[cfg(test)]
            test_hook: None,
        }
    }

    pub fn run<T>(
        &self,
        mut tray: Option<(&mut T, u32)>,
        runtime: &mut dyn crate::platforms::windows::runtime::RuntimeDriver,
    ) -> Result<(), HotkeyStartupError>
    where
        T: TrayWindow
            + crate::platforms::windows::runtime::TraySurface
            + crate::platforms::windows::tray::ShellEffect,
    {
        use crate::platforms::windows::runtime::RuntimeEvent;
        use crate::platforms::windows::tray::{ShellEvent, shell_event};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, MSG, TranslateMessage, WM_HOTKEY,
        };

        let result = loop {
            let mut message = MSG::default();
            // SAFETY: message points to valid writable storage.
            let result = unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) };
            if result <= 0 {
                if result == -1 {
                    break Err(HotkeyStartupError::Other(format!(
                        "failed to read the wcenter message loop: {}",
                        std::io::Error::last_os_error()
                    )));
                }
                break Ok(());
            }
            if message.message == WM_HOTKEY
                && message.wParam == TRIGGER_ID as usize
                && message.hwnd == self.hwnd
            {
                if !runtime.dispatch(RuntimeEvent::Hotkey) {
                    break Ok(());
                }
                if let Some((tray, _)) = &mut tray {
                    let _ = runtime.update_tray_menu(*tray);
                }
                continue;
            }
            if message.message == crate::platforms::windows::runtime::CONTROL_MESSAGE
                && message.hwnd == self.hwnd
            {
                if message.wParam == usize::MAX {
                    // SAFETY: post_bytes transferred one Box<RuntimeEvent>.
                    let event = unsafe { *Box::from_raw(message.lParam as *mut RuntimeEvent) };
                    let keep_running = runtime.dispatch(event);
                    if !keep_running {
                        break Ok(());
                    }
                    if let Some((tray, _)) = &mut tray {
                        let _ = runtime.update_tray_menu(*tray);
                    }
                    continue;
                }
                if let Some(request) =
                    crate::platforms::windows::runtime::control_request(message.wParam)
                {
                    if !runtime.dispatch(RuntimeEvent::Control(request)) {
                        break Ok(());
                    }
                    if let Some((tray, _)) = &mut tray {
                        let _ = runtime.update_tray_menu(*tray);
                    }
                    continue;
                }
            }
            if let Some((tray, taskbar_created)) = &mut tray {
                if let Some(event) = shell_event(
                    message.message,
                    *taskbar_created,
                    tray.hwnd(),
                    tray.callback_message(),
                    message.hwnd as usize,
                    message.lParam,
                ) {
                    match event {
                        ShellEvent::IconCallback(_) => {
                            if !dispatch_tray_action(*tray, runtime) {
                                break Ok(());
                            }
                        }
                        ShellEvent::TaskbarCreated => {
                            if !crate::platforms::windows::runtime::dispatch_taskbar_created_with(
                                *tray, runtime,
                            ) {
                                break Ok(());
                            }
                        }
                    }
                    continue;
                }
            }
            // SAFETY: GetMessageW initialized message for this thread.
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        };
        let mut control = self
            .control
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        control.main_loop_stopped = true;
        control.loop_stopped.notify_all();
        result
    }
}

#[cfg(any(target_os = "windows", test))]
pub trait TrayWindow {
    fn hwnd(&self) -> usize;
    fn callback_message(&self) -> u32;
    fn choose_action(
        &mut self,
    ) -> std::io::Result<Option<crate::platforms::windows::tray::MenuAction>>;
    fn recreate_icon(&mut self) -> std::io::Result<()>;
}

#[cfg(target_os = "windows")]
fn dispatch_tray_action<T, R>(tray: &mut T, runtime: &mut R) -> bool
where
    T: TrayWindow + crate::platforms::windows::runtime::TraySurface,
    R: crate::platforms::windows::runtime::RuntimeDriver + ?Sized,
{
    let action = match tray.choose_action() {
        Ok(action) => action,
        Err(error) => {
            runtime.report_tray_error(&format!("tray menu failed: {error}"));
            return true;
        }
    };
    if let Some(action) = action {
        let request = match runtime.tray_request(action) {
            Ok(request) => request,
            Err(error) => {
                runtime.report_tray_error(&format!("tray action failed: {error}"));
                return true;
            }
        };
        if !runtime.dispatch(crate::platforms::windows::runtime::RuntimeEvent::Control(
            request,
        )) {
            return false;
        }
    }
    if let Err(error) = runtime.update_tray_menu(tray) {
        runtime.report_tray_error(&format!("tray menu refresh failed: {error}"));
    }
    true
}

#[cfg(target_os = "windows")]
impl TrayWindow for crate::platforms::windows::tray::WindowsTray {
    fn hwnd(&self) -> usize {
        crate::platforms::windows::tray::WindowsTray::hwnd(self) as usize
    }

    fn callback_message(&self) -> u32 {
        crate::platforms::windows::tray::WindowsTray::callback_message(self)
    }

    fn choose_action(
        &mut self,
    ) -> std::io::Result<Option<crate::platforms::windows::tray::MenuAction>> {
        crate::platforms::windows::tray::WindowsTray::choose_action(self)
    }

    fn recreate_icon(&mut self) -> std::io::Result<()> {
        crate::platforms::windows::tray::ShellEffect::update_icon_after_taskbar_created(self)
    }
}

#[cfg(target_os = "windows")]
impl MessageWindowHandle {
    fn hwnd(&self) -> Result<windows_sys::Win32::Foundation::HWND, HotkeyStartupError> {
        let control = self
            .control
            .lock()
            .map_err(|error| HotkeyStartupError::Other(error.to_string()))?;
        if !control.alive {
            return Err(HotkeyStartupError::Other(
                "the wcenter message window is no longer available".into(),
            ));
        }
        Ok(control.hwnd as windows_sys::Win32::Foundation::HWND)
    }

    pub fn post_control(
        self,
        request: crate::application::Request,
    ) -> Result<(), HotkeyStartupError> {
        use crate::platforms::windows::runtime::{CONTROL_MESSAGE, control_command};
        use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

        let command = control_command(request).ok_or_else(|| {
            HotkeyStartupError::Other(format!("runtime control does not support {request:?}"))
        })?;
        let control = self
            .control
            .lock()
            .map_err(|error| HotkeyStartupError::Other(error.to_string()))?;
        if !control.alive {
            return Err(HotkeyStartupError::Other(
                "the wcenter message window is no longer available".into(),
            ));
        }
        // SAFETY: the liveness mutex excludes MessageWindow::drop until after
        // PostMessageW returns, and the HWND value is not a Rust reference.
        let posted = unsafe {
            PostMessageW(
                control.hwnd as windows_sys::Win32::Foundation::HWND,
                CONTROL_MESSAGE,
                command,
                0,
            )
        };
        if posted == 0 {
            return Err(HotkeyStartupError::Other(format!(
                "failed to post the Windows runtime control: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }

    pub fn post_bytes(
        &self,
        bytes: Vec<u8>,
        reply: std::sync::mpsc::Sender<crate::platforms::windows::control::DispatchOutcome>,
    ) -> Result<(), HotkeyStartupError> {
        #[cfg(test)]
        if let Some(hook) = &self.test_hook {
            let outcome = hook
                .reply
                .lock()
                .expect("synthetic message reply")
                .take()
                .ok_or_else(|| HotkeyStartupError::Other("synthetic reply exhausted".into()))?;
            let _ = reply.send(outcome);
            return Ok(());
        }
        use crate::platforms::windows::runtime::{CONTROL_MESSAGE, RuntimeEvent};
        use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

        let event = Box::new(RuntimeEvent::ControlBytes { bytes, reply });
        let raw = Box::into_raw(event);
        let control = self
            .control
            .lock()
            .map_err(|error| HotkeyStartupError::Other(error.to_string()))?;
        if !control.alive {
            // SAFETY: this call did not hand ownership to the message loop.
            drop(unsafe { Box::from_raw(raw) });
            return Err(HotkeyStartupError::Other(
                "the wcenter message window is no longer available".into(),
            ));
        }
        // SAFETY: the message loop reclaims the one heap pointer from lParam.
        let posted = unsafe {
            PostMessageW(
                control.hwnd as windows_sys::Win32::Foundation::HWND,
                CONTROL_MESSAGE,
                usize::MAX,
                raw as isize,
            )
        };
        if posted == 0 {
            // SAFETY: PostMessageW failed and did not take pointer ownership.
            drop(unsafe { Box::from_raw(raw) });
            return Err(HotkeyStartupError::Other(format!(
                "failed to post the Windows runtime control: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }

    pub fn stop_loop(&self) -> Result<(), HotkeyStartupError> {
        #[cfg(test)]
        if let Some(hook) = &self.test_hook {
            if hook.stop_error.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(HotkeyStartupError::Other(
                    "synthetic message-loop stop failed".into(),
                ));
            }
            hook.stopped_loops
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return Ok(());
        }
        self.wake_message_loop().map_err(|error| {
            HotkeyStartupError::Other(format!("failed to stop the Windows message loop: {error}"))
        })
    }

    /// Records a fatal failure discovered off the message-loop thread.
    pub fn request_runtime_exit(
        &self,
        reason: RuntimeExitReason,
    ) -> Result<(), HotkeyStartupError> {
        self.record_runtime_exit(reason)?;
        self.wake_message_loop()
    }

    fn record_runtime_exit(&self, reason: RuntimeExitReason) -> Result<(), HotkeyStartupError> {
        let exit = Arc::clone(
            &self
                .control
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .runtime_exit,
        );
        let mut exit = exit.lock().unwrap_or_else(|poison| poison.into_inner());
        if exit.is_none() {
            *exit = Some(reason);
        }
        Ok(())
    }

    fn wake_message_loop(&self) -> Result<(), HotkeyStartupError> {
        #[cfg(test)]
        if let Some(hook) = &self.test_hook {
            if hook.stop_error.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(HotkeyStartupError::Other(
                    "synthetic message-loop stop failed".into(),
                ));
            }
            return Ok(());
        }
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            PostMessageW, PostThreadMessageW, WM_CLOSE, WM_QUIT,
        };
        let control = self
            .control
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if !control.alive {
            return Err(HotkeyStartupError::Other(
                "the wcenter message window is no longer available".into(),
            ));
        }
        // SAFETY: the liveness mutex excludes MessageWindow::drop until after
        // PostMessageW returns, and the HWND value is not a Rust reference.
        let posted = unsafe {
            PostMessageW(
                control.hwnd as windows_sys::Win32::Foundation::HWND,
                WM_CLOSE,
                0,
                0,
            )
        };
        if posted != 0 {
            return Ok(());
        }
        let window_error = std::io::Error::last_os_error();
        // SAFETY: WM_QUIT without an HWND wakes this exact owner thread and
        // carries no borrowed pointer.
        let thread_posted = unsafe { PostThreadMessageW(control.main_thread_id, WM_QUIT, 0, 0) };
        if thread_posted == 0 {
            return Err(HotkeyStartupError::Other(format!(
                "failed to wake the Windows message loop (window message: {window_error}; thread message: {})",
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn mark_main_loop_stopped_for_test(&self) {
        let mut control = self
            .control
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        control.main_loop_stopped = true;
        control.loop_stopped.notify_all();
    }

    pub fn post_ipc_write_complete(&self) -> Result<(), HotkeyStartupError> {
        #[cfg(test)]
        if self.test_hook.as_ref().is_some_and(|hook| {
            hook.completion_error
                .load(std::sync::atomic::Ordering::SeqCst)
        }) {
            let error = "failed to post IPC write completion";
            let _ = self.record_runtime_exit(RuntimeExitReason::CompletionPostFailed(error.into()));
            return Err(HotkeyStartupError::Other(error.into()));
        }
        #[cfg(test)]
        if let Some(hook) = &self.test_hook {
            hook.posted_completions
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return Ok(());
        }
        use crate::platforms::windows::runtime::{CONTROL_MESSAGE, RuntimeEvent};
        use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

        let control = self
            .control
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if !control.alive {
            drop(control);
            let error = "the wcenter message window is no longer available";
            let _ = self.record_runtime_exit(RuntimeExitReason::CompletionPostFailed(error.into()));
            return Err(HotkeyStartupError::Other(error.into()));
        }
        let event = Box::new(RuntimeEvent::IpcWriteComplete);
        let raw = Box::into_raw(event);
        // SAFETY: the message loop reclaims the one heap pointer from lParam.
        let posted = unsafe {
            PostMessageW(
                control.hwnd as windows_sys::Win32::Foundation::HWND,
                CONTROL_MESSAGE,
                usize::MAX,
                raw as isize,
            )
        };
        if posted == 0 {
            drop(unsafe { Box::from_raw(raw) });
            let error = format!(
                "failed to post IPC write completion: {}",
                std::io::Error::last_os_error()
            );
            drop(control);
            let _ =
                self.record_runtime_exit(RuntimeExitReason::CompletionPostFailed(error.clone()));
            return Err(HotkeyStartupError::Other(error));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn synthetic(reply: crate::platforms::windows::control::DispatchOutcome) -> Self {
        Self {
            control: Arc::new(Mutex::new(MessageWindowControlState {
                hwnd: 0,
                alive: true,
                main_thread_id: 0,
                runtime_exit: Arc::default(),
                loop_stopped: Arc::new(std::sync::Condvar::new()),
                main_loop_stopped: false,
            })),
            test_hook: Some(std::sync::Arc::new(TestMessageWindowHook {
                reply: std::sync::Mutex::new(Some(reply)),
                posted_completions: std::sync::atomic::AtomicUsize::new(0),
                completion_error: std::sync::atomic::AtomicBool::new(false),
                stop_error: std::sync::atomic::AtomicBool::new(false),
                stopped_loops: std::sync::atomic::AtomicUsize::new(0),
            })),
        }
    }

    #[cfg(test)]
    pub(crate) fn fail_completion_posts(&self) {
        self.test_hook
            .as_ref()
            .expect("synthetic handle")
            .completion_error
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn allow_completion_posts(&self) {
        self.test_hook
            .as_ref()
            .expect("synthetic handle")
            .completion_error
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn fail_stop_loops(&self) {
        self.test_hook
            .as_ref()
            .expect("synthetic handle")
            .stop_error
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn posted_completions(&self) -> usize {
        self.test_hook
            .as_ref()
            .expect("synthetic handle")
            .posted_completions
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn stopped_loops(&self) -> usize {
        self.test_hook
            .as_ref()
            .expect("synthetic handle")
            .stopped_loops
            .load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(target_os = "windows")]
impl Drop for MessageWindow {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, UnregisterClassW};

        let mut control = self
            .control
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        control.alive = false;
        drop(control);
        // SAFETY: this object owns the message-only window and registered class.
        unsafe {
            DestroyWindow(self.hwnd);
            UnregisterClassW(
                self.class_name.as_ptr(),
                windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()),
            );
        }
    }
}

#[cfg(target_os = "windows")]
impl MessageWindowHandle {
    pub fn take_runtime_exit(&self) -> Option<RuntimeExitReason> {
        self.control
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .runtime_exit
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
    }

    pub fn wait_for_main_loop_exit(&self, timeout: std::time::Duration) -> bool {
        let control = self
            .control
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let loop_stopped = Arc::clone(&control.loop_stopped);
        let (control, _) = loop_stopped
            .wait_timeout_while(control, timeout, |control| !control.main_loop_stopped)
            .unwrap_or_else(|poison| poison.into_inner());
        control.main_loop_stopped
    }

    pub fn main_loop_stopped(&self) -> bool {
        self.control
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .main_loop_stopped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn occupied_hotkey_has_a_visible_shortcut_specific_error() {
        assert_eq!(
            HotkeyStartupError::Conflict.to_string(),
            TRIGGER_CONFLICT_MESSAGE
        );
        assert!(TRIGGER_CONFLICT_MESSAGE.contains("Ctrl+Alt+C"));
        assert!(TRIGGER_CONFLICT_MESSAGE.contains("shortcut may already be in use"));
    }

    #[test]
    fn registration_lifetime_is_not_tied_to_active_or_paused_state() {
        let mut registration = HotkeyRegistration::synthetic(true);
        assert!(registration.is_registered());
        registration.release();
        assert!(!registration.is_registered());
    }
}
