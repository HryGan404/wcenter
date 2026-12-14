//! Fixed Windows Trigger registration and message-loop event classification.

#[cfg(target_os = "windows")]
use std::sync::{Arc, Mutex};

pub const TRIGGER_ID: i32 = 0x5743;
pub const TRIGGER_MODIFIERS: u32 = 0x0001 | 0x0002 | 0x4000;
pub const TRIGGER_KEY: u32 = 0x43;
pub const TRIGGER_CONFLICT_MESSAGE: &str =
    "failed to register Ctrl+Alt+C (the shortcut may already be in use)";

#[derive(Debug, PartialEq)]
pub enum HotkeyStartupError {
    Conflict,
    Other(String),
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

impl crate::windows::runtime::CleanupStep for HotkeyRegistration {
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
    class_registered: bool,
    control: MessageWindowControl,
}

#[cfg(target_os = "windows")]
#[derive(Clone)]
pub struct MessageWindowHandle {
    control: MessageWindowControl,
}

#[cfg(target_os = "windows")]
type MessageWindowControl = Arc<Mutex<MessageWindowControlState>>;

#[cfg(target_os = "windows")]
struct MessageWindowControlState {
    hwnd: usize,
    alive: bool,
}

#[cfg(target_os = "windows")]
impl MessageWindow {
    pub fn create() -> Result<Self, HotkeyStartupError> {
        Self::create_with_suffix("prod")
    }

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
        Ok(Self {
            hwnd,
            class_name,
            class_registered: false,
            control: Arc::new(Mutex::new(MessageWindowControlState {
                hwnd: hwnd as usize,
                alive: true,
            })),
        })
    }

    pub fn handle(&self) -> MessageWindowHandle {
        MessageWindowHandle {
            control: Arc::clone(&self.control),
        }
    }

    pub fn run<F>(&self, mut on_event: F) -> Result<(), HotkeyStartupError>
    where
        F: FnMut(crate::windows::runtime::RuntimeEvent) -> bool,
    {
        use crate::windows::runtime::{CONTROL_MESSAGE, RuntimeEvent, control_request};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, MSG, TranslateMessage, WM_HOTKEY,
        };

        loop {
            let mut message = MSG::default();
            // SAFETY: message points to valid writable storage and the HWND is
            // not filtered, so WM_HOTKEY is delivered.
            let result = unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) };
            if result <= 0 {
                if result == -1 {
                    return Err(HotkeyStartupError::Other(format!(
                        "failed to read the wcenter message loop: {}",
                        std::io::Error::last_os_error()
                    )));
                }
                return Ok(());
            }
            if message.message == WM_HOTKEY
                && message.wParam == TRIGGER_ID as usize
                && message.hwnd == self.hwnd
            {
                if !on_event(RuntimeEvent::Hotkey) {
                    return Ok(());
                }
                continue;
            }
            if message.message == CONTROL_MESSAGE && message.hwnd == self.hwnd {
                if message.wParam == usize::MAX {
                    // SAFETY: post_bytes transferred one Box<RuntimeEvent>.
                    let event = unsafe { *Box::from_raw(message.lParam as *mut RuntimeEvent) };
                    if !on_event(event) {
                        return Ok(());
                    }
                    continue;
                }
                if let Some(request) = control_request(message.wParam) {
                    if !on_event(RuntimeEvent::Control(request)) {
                        return Ok(());
                    }
                    continue;
                }
            }
            // SAFETY: GetMessageW initialized message for this thread.
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    pub fn run_with_tray<T>(
        &self,
        tray: &mut T,
        taskbar_created: u32,
        runtime: &mut dyn crate::windows::runtime::RuntimeDriver,
    ) -> Result<(), HotkeyStartupError>
    where
        T: TrayWindow + crate::windows::runtime::TraySurface,
    {
        use crate::windows::runtime::RuntimeEvent;
        use crate::windows::tray::{ShellEvent, shell_event};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, MSG, TranslateMessage, WM_HOTKEY,
        };

        loop {
            let mut message = MSG::default();
            // SAFETY: message points to valid writable storage.
            let result = unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) };
            if result <= 0 {
                if result == -1 {
                    return Err(HotkeyStartupError::Other(format!(
                        "failed to read the wcenter message loop: {}",
                        std::io::Error::last_os_error()
                    )));
                }
                return Ok(());
            }
            if message.message == WM_HOTKEY
                && message.wParam == TRIGGER_ID as usize
                && message.hwnd == self.hwnd
            {
                if !runtime.dispatch(RuntimeEvent::Hotkey) {
                    return Ok(());
                }
                let _ = runtime.update_tray_menu(tray);
                continue;
            }
            if message.message == crate::windows::runtime::CONTROL_MESSAGE
                && message.hwnd == self.hwnd
            {
                if message.wParam == usize::MAX {
                    // SAFETY: post_bytes transferred one Box<RuntimeEvent>.
                    let event = unsafe { *Box::from_raw(message.lParam as *mut RuntimeEvent) };
                    if !runtime.dispatch(event) {
                        return Ok(());
                    }
                    let _ = runtime.update_tray_menu(tray);
                    continue;
                }
                if let Some(request) = crate::windows::runtime::control_request(message.wParam) {
                    if !runtime.dispatch(RuntimeEvent::Control(request)) {
                        return Ok(());
                    }
                    let _ = runtime.update_tray_menu(tray);
                    continue;
                }
            }
            if let Some(event) = shell_event(
                message.message,
                taskbar_created,
                tray.hwnd(),
                tray.callback_message(),
                message.hwnd as usize,
                message.lParam,
            ) {
                match event {
                    ShellEvent::IconCallback(_) => {
                        if !dispatch_tray_action(tray, runtime)? {
                            return Ok(());
                        }
                        let _ = runtime.update_tray_menu(tray);
                    }
                    ShellEvent::TaskbarCreated => {
                        if !dispatch_taskbar_created(tray, runtime)? {
                            return Ok(());
                        }
                        let _ = runtime.update_tray_menu(tray);
                    }
                }
                continue;
            }
            // SAFETY: GetMessageW initialized message for this thread.
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub trait TrayWindow {
    fn hwnd(&self) -> usize;
    fn callback_message(&self) -> u32;
    fn choose_action(&mut self) -> std::io::Result<Option<crate::windows::tray::MenuAction>>;
    fn recreate_icon(&mut self) -> std::io::Result<()>;
}

#[cfg(target_os = "windows")]
pub fn dispatch_tray_action<T, R>(tray: &mut T, runtime: &mut R) -> Result<bool, HotkeyStartupError>
where
    T: TrayWindow + crate::windows::runtime::TraySurface,
    R: crate::windows::runtime::RuntimeDriver + ?Sized,
{
    let action = tray
        .choose_action()
        .map_err(|error| HotkeyStartupError::Other(error.to_string()))?;
    if let Some(action) = action {
        let request = runtime
            .tray_request(action)
            .map_err(|error| HotkeyStartupError::Other(error.to_string()))?;
        if !runtime.dispatch(crate::windows::runtime::RuntimeEvent::Control(request)) {
            return Ok(false);
        }
    }
    runtime
        .update_tray_menu(tray)
        .map_err(|error| HotkeyStartupError::Other(error.to_string()))?;
    Ok(true)
}

#[cfg(any(target_os = "windows", test))]
pub fn apply_tray_click<T, R>(tray: &mut T, runtime: &mut R, event: u32) -> Result<bool, String>
where
    T: TrayClick,
    R: crate::windows::runtime::RuntimeDriver + ?Sized,
{
    if crate::windows::tray::classify_icon_callback(event).is_none() {
        return Ok(true);
    }
    let action = tray.choose_action().map_err(|error| error.to_string())?;
    let Some(action) = action else {
        return Ok(true);
    };
    let request = runtime
        .tray_request(action)
        .map_err(|error| error.to_string())?;
    let keep_running = runtime.dispatch(crate::windows::runtime::RuntimeEvent::Control(request));
    Ok(keep_running)
}

pub trait TrayClick {
    fn choose_action(&mut self) -> std::io::Result<Option<crate::windows::tray::MenuAction>>;
}

#[cfg(target_os = "windows")]
pub fn dispatch_taskbar_created<T, R>(
    tray: &mut T,
    runtime: &mut R,
) -> Result<bool, HotkeyStartupError>
where
    T: TrayWindow + crate::windows::runtime::TraySurface,
    R: crate::windows::runtime::RuntimeDriver + ?Sized,
{
    tray.recreate_icon()
        .map_err(|error| HotkeyStartupError::Other(error.to_string()))?;
    let keep_running = runtime.dispatch(crate::windows::runtime::RuntimeEvent::TrayTaskbarCreated);
    runtime
        .update_tray_menu(tray)
        .map_err(|error| HotkeyStartupError::Other(error.to_string()))?;
    Ok(keep_running)
}

#[cfg(any(target_os = "windows", test))]
pub fn apply_taskbar_created<T, R>(
    tray: &mut T,
    runtime: &mut R,
    registered_taskbar_created: u32,
    message: u32,
) -> Result<Option<bool>, String>
where
    T: TrayIcon,
    R: crate::windows::runtime::RuntimeDriver + ?Sized,
{
    if crate::windows::tray::classify_shell_message(message, registered_taskbar_created)
        != Some(crate::windows::tray::ShellEvent::TaskbarCreated)
    {
        return Ok(None);
    }
    tray.recreate_icon().map_err(|error| error.to_string())?;
    Ok(Some(runtime.dispatch(
        crate::windows::runtime::RuntimeEvent::TrayTaskbarCreated,
    )))
}

pub trait TrayIcon {
    fn recreate_icon(&mut self) -> std::io::Result<()>;
}

#[cfg(target_os = "windows")]
impl TrayWindow for crate::windows::tray::WindowsTray {
    fn hwnd(&self) -> usize {
        crate::windows::tray::WindowsTray::hwnd(self) as usize
    }

    fn callback_message(&self) -> u32 {
        crate::windows::tray::WindowsTray::callback_message(self)
    }

    fn choose_action(&mut self) -> std::io::Result<Option<crate::windows::tray::MenuAction>> {
        crate::windows::tray::WindowsTray::choose_action(self)
    }

    fn recreate_icon(&mut self) -> std::io::Result<()> {
        crate::windows::tray::WindowsTray::rebuild_icon(self)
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
        use crate::windows::runtime::{CONTROL_MESSAGE, control_command};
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
        reply: std::sync::mpsc::Sender<Vec<u8>>,
    ) -> Result<(), HotkeyStartupError> {
        use crate::windows::runtime::{CONTROL_MESSAGE, RuntimeEvent};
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
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

        let control = self
            .control
            .lock()
            .map_err(|error| HotkeyStartupError::Other(error.to_string()))?;
        if !control.alive {
            return Err(HotkeyStartupError::Other(
                "the wcenter message window is no longer available".into(),
            ));
        }
        // SAFETY: the liveness mutex excludes destruction until this post returns.
        let posted = unsafe {
            PostMessageW(
                control.hwnd as windows_sys::Win32::Foundation::HWND,
                WM_CLOSE,
                0,
                0,
            )
        };
        if posted == 0 {
            return Err(HotkeyStartupError::Other(format!(
                "failed to stop the Windows message loop: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }

    pub fn post_ipc_write_complete(&self) -> Result<(), HotkeyStartupError> {
        use crate::windows::runtime::{CONTROL_MESSAGE, RuntimeEvent};
        use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

        let event = Box::new(RuntimeEvent::IpcWriteComplete);
        let raw = Box::into_raw(event);
        let control = self
            .control
            .lock()
            .map_err(|error| HotkeyStartupError::Other(error.to_string()))?;
        if !control.alive {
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
            drop(unsafe { Box::from_raw(raw) });
            return Err(HotkeyStartupError::Other(format!(
                "failed to post IPC write completion: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
pub fn is_quit_message(message: &windows_sys::Win32::UI::WindowsAndMessaging::MSG) -> bool {
    message.message == windows_sys::Win32::UI::WindowsAndMessaging::WM_QUIT
        && message.hwnd.is_null()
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
            if self.class_registered {
                UnregisterClassW(
                    self.class_name.as_ptr(),
                    windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::Request;

    #[test]
    fn fixed_trigger_uses_control_alt_c_without_auto_repeat() {
        assert_eq!(TRIGGER_MODIFIERS, 0x4003);
        assert_eq!(TRIGGER_KEY, u32::from(b'C'));
        assert_eq!(
            TRIGGER_CONFLICT_MESSAGE,
            "failed to register Ctrl+Alt+C (the shortcut may already be in use)"
        );
    }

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

    #[test]
    fn runtime_control_has_only_pause_resume_and_quit_commands() {
        use crate::application::Request;
        use crate::windows::runtime::{CONTROL_MESSAGE, control_command, control_request};

        assert_eq!(CONTROL_MESSAGE, 0x8001);
        for request in [Request::Pause, Request::Resume, Request::Quit] {
            let command = control_command(request).expect("supported control command");
            assert_eq!(control_request(command), Some(request));
        }
        assert_eq!(control_request(usize::MAX), None);
        assert_eq!(control_command(Request::Trigger), None);
    }

    struct FakeTray {
        action: Option<crate::windows::tray::MenuAction>,
        icon_rebuilds: usize,
    }

    impl TrayClick for FakeTray {
        fn choose_action(&mut self) -> std::io::Result<Option<crate::windows::tray::MenuAction>> {
            Ok(self.action)
        }
    }

    impl TrayIcon for FakeTray {
        fn recreate_icon(&mut self) -> std::io::Result<()> {
            self.icon_rebuilds += 1;
            Ok(())
        }
    }

    struct FakeRuntime {
        requests: Vec<Request>,
        events: Vec<&'static str>,
        model: crate::windows::tray::MenuModel,
    }

    impl crate::windows::runtime::RuntimeDriver for FakeRuntime {
        fn dispatch(&mut self, event: crate::windows::runtime::RuntimeEvent) -> bool {
            match event {
                crate::windows::runtime::RuntimeEvent::Control(request) => {
                    self.requests.push(request);
                    if request == Request::Pause {
                        self.model = crate::windows::tray::MenuModel::new(
                            crate::application::RunState::Paused,
                            false,
                        );
                    }
                    self.events.push("control");
                }
                crate::windows::runtime::RuntimeEvent::TrayTaskbarCreated => {
                    self.events.push("taskbar-created")
                }
                _ => self.events.push("other"),
            }
            true
        }

        fn tray_request(
            &self,
            action: crate::windows::tray::MenuAction,
        ) -> Result<Request, crate::windows::tray::TrayServiceError> {
            Ok(crate::windows::tray::request_for_action(
                action,
                if self.model.items[0].label == "Pause" {
                    crate::application::RunState::Active
                } else {
                    crate::application::RunState::Paused
                },
                false,
            ))
        }

        fn update_tray_menu(
            &mut self,
            _tray: &mut dyn crate::windows::runtime::TraySurface,
        ) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn tray_click_delegates_to_a_runtime_control_request() {
        let mut tray = FakeTray {
            action: Some(crate::windows::tray::MenuAction::TogglePause),
            icon_rebuilds: 0,
        };
        let model =
            crate::windows::tray::MenuModel::new(crate::application::RunState::Active, false);
        let mut runtime = FakeRuntime {
            requests: Vec::new(),
            events: Vec::new(),
            model: model.clone(),
        };
        assert_eq!(apply_tray_click(&mut tray, &mut runtime, 0x0202), Ok(true));
        assert_eq!(runtime.requests, [Request::Pause]);
        assert_eq!(runtime.model.items[0].label, "Resume");
    }

    #[test]
    fn taskbar_recovery_recreates_only_the_icon() {
        let mut tray = FakeTray {
            action: None,
            icon_rebuilds: 0,
        };
        let mut runtime = FakeRuntime {
            requests: Vec::new(),
            events: Vec::new(),
            model: crate::windows::tray::MenuModel::new(
                crate::application::RunState::Active,
                false,
            ),
        };
        assert_eq!(
            apply_taskbar_created(&mut tray, &mut runtime, 0xC123, 0xC123),
            Ok(Some(true))
        );
        assert_eq!(tray.icon_rebuilds, 1);
        assert_eq!(runtime.events, ["taskbar-created"]);
        assert!(runtime.requests.is_empty());
    }
}
