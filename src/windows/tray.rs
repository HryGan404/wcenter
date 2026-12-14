//! Native Windows notification-area adapter.

use crate::application::{ApplicationService, Request, Response, RunState};
use crate::system::WindowSystem;

pub const ICON_ID: u32 = 1;
pub const TASKBAR_CREATED_MESSAGE: &str = "TaskbarCreated";
pub const CALLBACK_MESSAGE: u32 = 0x8002;
pub const PAUSE_COMMAND: usize = 1;
pub const AUTOSTART_COMMAND: usize = 2;
pub const QUIT_COMMAND: usize = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuAction {
    TogglePause,
    ToggleAutostart,
    Quit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MenuItem {
    pub label: &'static str,
    pub action: MenuAction,
    pub checked: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MenuModel {
    pub items: Vec<MenuItem>,
}

impl MenuModel {
    pub fn new(state: RunState, autostart: bool) -> Self {
        Self {
            items: vec![
                MenuItem {
                    label: match state {
                        RunState::Active => "Pause",
                        RunState::Paused => "Resume",
                    },
                    action: MenuAction::TogglePause,
                    checked: false,
                },
                MenuItem {
                    label: "Autostart",
                    action: MenuAction::ToggleAutostart,
                    checked: autostart,
                },
                MenuItem {
                    label: "Quit",
                    action: MenuAction::Quit,
                    checked: false,
                },
            ],
        }
    }

    pub fn from_service<W>(service: &ApplicationService<W>) -> Result<Self, TrayServiceError>
    where
        W: WindowSystem,
    {
        match service.request(Request::Status)? {
            Response::Status { state, autostart } => Ok(Self::new(state, autostart)),
            _ => Err(TrayServiceError::UnexpectedServiceResponse),
        }
    }
}

pub fn request_from_service<W>(
    service: &ApplicationService<W>,
    action: MenuAction,
) -> Result<Request, TrayServiceError>
where
    W: WindowSystem,
{
    match action {
        MenuAction::TogglePause => Ok(match service.state() {
            RunState::Active => Request::Pause,
            RunState::Paused => Request::Resume,
        }),
        MenuAction::ToggleAutostart => match service.request(Request::Status)? {
            Response::Status { autostart, .. } => {
                Ok(request_for_action(action, RunState::Active, autostart))
            }
            _ => Err(TrayServiceError::UnexpectedServiceResponse),
        },
        MenuAction::Quit => Ok(Request::Quit),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TrayServiceError {
    #[error("{0}")]
    Service(#[from] crate::application::ServiceError),
    #[error("application service did not return Status")]
    UnexpectedServiceResponse,
}

pub fn request_for_action(action: MenuAction, state: RunState, autostart: bool) -> Request {
    match action {
        MenuAction::TogglePause => match state {
            RunState::Active => Request::Pause,
            RunState::Paused => Request::Resume,
        },
        MenuAction::ToggleAutostart => Request::Autostart(if autostart {
            crate::application::AutostartRequest::Off
        } else {
            crate::application::AutostartRequest::On
        }),
        MenuAction::Quit => Request::Quit,
    }
}

pub fn request_from_menu_command(command: usize) -> Option<MenuAction> {
    match command {
        PAUSE_COMMAND => Some(MenuAction::TogglePause),
        AUTOSTART_COMMAND => Some(MenuAction::ToggleAutostart),
        QUIT_COMMAND => Some(MenuAction::Quit),
        _ => None,
    }
}

pub fn command_for_action(action: MenuAction) -> usize {
    match action {
        MenuAction::TogglePause => PAUSE_COMMAND,
        MenuAction::ToggleAutostart => AUTOSTART_COMMAND,
        MenuAction::Quit => QUIT_COMMAND,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellEvent {
    TaskbarCreated,
    IconCallback(u32),
}

pub fn classify_shell_message(message: u32, registered_taskbar_created: u32) -> Option<ShellEvent> {
    (registered_taskbar_created != 0 && message == registered_taskbar_created)
        .then_some(ShellEvent::TaskbarCreated)
}

pub fn classify_icon_callback(event: u32) -> Option<ShellEvent> {
    (event == 0x0400
        || event == 0x0401
        || event == 0x0402
        || event == 0x0403
        || event == 0x0404
        || event == 0x0405
        || event == 0x0202
        || event == 0x0205
        || event == 0x007B)
        .then_some(ShellEvent::IconCallback(event))
}

pub fn shell_event(
    message: u32,
    registered_taskbar_created: u32,
    tray_hwnd: usize,
    tray_callback_message: u32,
    current_hwnd: usize,
    lparam: isize,
) -> Option<ShellEvent> {
    if registered_taskbar_created != 0 && message == registered_taskbar_created {
        return Some(ShellEvent::TaskbarCreated);
    }
    if tray_hwnd != current_hwnd || message != tray_callback_message {
        return None;
    }
    // NOTIFYICON_VERSION_4 encodes the shell event in LOWORD(lParam).
    classify_icon_callback(lparam as u32 & 0xffff)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellDecision {
    OpenMenu,
    RecreateIcon,
}

pub fn decide_shell_event(message: u32, registered_taskbar_created: u32) -> Option<ShellDecision> {
    let event = classify_shell_message(message, registered_taskbar_created)?;
    match event {
        ShellEvent::TaskbarCreated => Some(ShellDecision::RecreateIcon),
        ShellEvent::IconCallback(_) => None,
    }
}

pub fn decide_icon_event(event: u32) -> Option<ShellDecision> {
    classify_icon_callback(event).map(|_| ShellDecision::OpenMenu)
}

pub trait ShellEffect {
    type Icon;

    fn load_fallback_icon(&self) -> std::io::Result<Self::Icon>;
    fn register_taskbar_created(&self) -> std::io::Result<u32>;
    fn add_icon(&mut self, icon: &Self::Icon, callback_message: u32) -> std::io::Result<()>;
    fn update_menu(&mut self, menu: &MenuModel) -> std::io::Result<()>;
    fn remove_icon(&mut self);

    fn update_icon_after_taskbar_created(&mut self) -> std::io::Result<()>;
}

impl<T> ShellEffect for &mut T
where
    T: ShellEffect,
{
    type Icon = T::Icon;

    fn load_fallback_icon(&self) -> std::io::Result<Self::Icon> {
        (**self).load_fallback_icon()
    }

    fn register_taskbar_created(&self) -> std::io::Result<u32> {
        (**self).register_taskbar_created()
    }

    fn add_icon(&mut self, icon: &Self::Icon, callback_message: u32) -> std::io::Result<()> {
        (**self).add_icon(icon, callback_message)
    }

    fn update_menu(&mut self, menu: &MenuModel) -> std::io::Result<()> {
        (**self).update_menu(menu)
    }

    fn remove_icon(&mut self) {
        (**self).remove_icon();
    }

    fn update_icon_after_taskbar_created(&mut self) -> std::io::Result<()> {
        (**self).update_icon_after_taskbar_created()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartupOutcome {
    Ready,
    Degraded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InitializedTray {
    pub outcome: StartupOutcome,
    pub taskbar_created: u32,
}

pub fn initialize_with_effects<E, D>(
    effects: &mut E,
    initial_model: &MenuModel,
    diagnostics: &D,
) -> InitializedTray
where
    E: ShellEffect,
    D: crate::effects::diagnostics::Diagnostics + ?Sized,
{
    let icon = match effects.load_fallback_icon() {
        Ok(icon) => icon,
        Err(error) => {
            effects.remove_icon();
            diagnostics.tray_error(&format!(
                "failed to load IDI_APPLICATION; continuing without tray: {error}"
            ));
            return InitializedTray {
                outcome: StartupOutcome::Degraded,
                taskbar_created: 0,
            };
        }
    };
    let taskbar_created = match effects.register_taskbar_created() {
        Ok(message) if message != 0 => message,
        Ok(_) => {
            diagnostics
                .tray_error("TaskbarCreated registration returned zero; continuing without tray");
            return InitializedTray {
                outcome: StartupOutcome::Degraded,
                taskbar_created: 0,
            };
        }
        Err(error) => {
            diagnostics.tray_error(&format!(
                "failed to register TaskbarCreated; continuing without tray: {error}"
            ));
            return InitializedTray {
                outcome: StartupOutcome::Degraded,
                taskbar_created: 0,
            };
        }
    };
    if let Err(error) = effects.update_menu(initial_model) {
        diagnostics.tray_error(&format!(
            "failed to build the tray menu; continuing without tray: {error}"
        ));
        return InitializedTray {
            outcome: StartupOutcome::Degraded,
            taskbar_created,
        };
    }
    if let Err(error) = effects.add_icon(&icon, CALLBACK_MESSAGE) {
        effects.remove_icon();
        diagnostics.tray_error(&format!(
            "failed to add the notification-area icon; continuing without tray: {error}"
        ));
        return InitializedTray {
            outcome: StartupOutcome::Degraded,
            taskbar_created,
        };
    }
    InitializedTray {
        outcome: StartupOutcome::Ready,
        taskbar_created,
    }
}

#[cfg(target_os = "windows")]
pub fn initialize(
    suffix: &str,
    initial_model: Option<&MenuModel>,
    diagnostics: &(dyn crate::effects::diagnostics::Diagnostics + Send + Sync),
) -> Option<(WindowsTray, u32)> {
    let mut tray = match WindowsTray::create(suffix) {
        Ok(tray) => tray,
        Err(error) => {
            diagnostics.tray_error(&format!(
                "failed to create the tray window; continuing without tray: {error}"
            ));
            return None;
        }
    };
    let Some(initial_model) = initial_model else {
        diagnostics.tray_error("failed to read the initial service state; continuing without tray");
        return None;
    };
    let initialized = initialize_with_effects(&mut tray, initial_model, diagnostics);
    if initialized.outcome == StartupOutcome::Ready {
        Some((tray, initialized.taskbar_created))
    } else {
        None
    }
}

#[cfg(target_os = "windows")]
pub fn load_fallback_icon() -> std::io::Result<windows_sys::Win32::UI::WindowsAndMessaging::HICON> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDI_APPLICATION, LoadIconW};

    // SAFETY: IDI_APPLICATION is a shared system icon, not an owned handle.
    let icon = unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) };
    if icon.is_null() {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(icon)
    }
}

#[cfg(target_os = "windows")]
pub struct WindowsTray {
    hwnd: windows_sys::Win32::Foundation::HWND,
    icon: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
    menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
    icon_present: bool,
    current_menu: Option<MenuModel>,
}

#[cfg(target_os = "windows")]
impl WindowsTray {
    pub fn create(suffix: &str) -> std::io::Result<Self> {
        use std::ptr;

        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, RegisterClassW, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
        };

        unsafe extern "system" fn window_proc(
            hwnd: windows_sys::Win32::Foundation::HWND,
            message: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(
                    hwnd, message, wparam, lparam,
                )
            }
        }

        let class_name = format!("wcenter-tray-window-{suffix}\0")
            .encode_utf16()
            .collect::<Vec<_>>();
        // SAFETY: null requests the current executable's module handle.
        let instance = unsafe { GetModuleHandleW(ptr::null()) };
        if instance.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class_name.as_ptr(),
            ..Default::default()
        };
        static CLASS_REGISTERED: std::sync::OnceLock<std::io::Result<()>> =
            std::sync::OnceLock::new();
        let registration = CLASS_REGISTERED.get_or_init(|| {
            // SAFETY: the class name and callback remain valid for this process.
            if unsafe { RegisterClassW(&class) } == 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
        if let Err(error) = registration {
            return Err(std::io::Error::new(error.kind(), error.to_string()));
        }
        // SAFETY: this creates a hidden top-level window so it receives the
        // shell's broadcast TaskbarCreated message.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class_name.as_ptr(),
                ptr::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self {
            hwnd,
            icon: std::ptr::null_mut(),
            menu: ptr::null_mut(),
            icon_present: false,
            current_menu: None,
        })
    }

    pub fn hwnd(&self) -> windows_sys::Win32::Foundation::HWND {
        self.hwnd
    }

    pub fn callback_message(&self) -> u32 {
        CALLBACK_MESSAGE
    }

    pub fn rebuild_icon(&mut self) -> std::io::Result<()> {
        self.remove_icon();
        self.add_icon()
    }

    pub fn choose_action(&mut self) -> std::io::Result<Option<MenuAction>> {
        self.show_menu()
    }

    pub fn sync(&mut self, model: &MenuModel) -> std::io::Result<()> {
        if self.current_menu.as_ref() == Some(model) {
            return Ok(());
        }
        self.rebuild_menu(model)
    }

    fn add_icon(&mut self) -> std::io::Result<()> {
        use windows_sys::Win32::UI::Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_SETVERSION, NOTIFYICON_VERSION_4,
            NOTIFYICONDATAW, Shell_NotifyIconW,
        };

        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: CALLBACK_MESSAGE,
            hIcon: self.icon,
            ..Default::default()
        };
        for (target, value) in data.szTip.iter_mut().zip("wcenter".encode_utf16()) {
            *target = value;
        }
        // SAFETY: NOTIFYICONDATAW is initialized and NUL-terminated in szTip.
        if unsafe { Shell_NotifyIconW(NIM_ADD, &data) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: the same icon identifies the item being versioned.
        unsafe {
            Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        self.icon_present = true;
        Ok(())
    }

    fn remove_icon(&mut self) {
        use windows_sys::Win32::UI::Shell::{NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW};

        let data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            ..Default::default()
        };
        // SAFETY: this adapter owns the notification-area item.
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data);
        }
        self.icon_present = false;
    }

    fn rebuild_menu(&mut self, model: &MenuModel) -> std::io::Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, DestroyMenu, MF_CHECKED, MF_STRING,
        };

        if !self.menu.is_null() {
            // SAFETY: this adapter owns the popup menu.
            unsafe {
                DestroyMenu(self.menu);
            }
            self.menu = std::ptr::null_mut();
        }
        self.current_menu = None;
        // SAFETY: user32 returns an owned popup menu handle.
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        for item in &model.items {
            let label = format!("{}\0", item.label)
                .encode_utf16()
                .collect::<Vec<_>>();
            let flags = MF_STRING | if item.checked { MF_CHECKED } else { 0 };
            // SAFETY: menu is live and label is NUL-terminated for the call.
            if unsafe { AppendMenuW(menu, flags, command_for_action(item.action), label.as_ptr()) }
                == 0
            {
                let error = std::io::Error::last_os_error();
                // SAFETY: this call has not published the menu.
                unsafe {
                    DestroyMenu(menu);
                }
                return Err(error);
            }
        }
        self.menu = menu;
        self.current_menu = Some(model.clone());
        Ok(())
    }

    fn show_menu(&self) -> std::io::Result<Option<MenuAction>> {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetCursorPos, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
            TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
        };

        let mut point = POINT::default();
        // SAFETY: point is writable storage for the current cursor position.
        if unsafe { GetCursorPos(&mut point) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: the hidden owner exists and Windows documents foregrounding
        // it before TrackPopupMenu so the menu dismisses correctly.
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }
        // SAFETY: the menu belongs to this hidden window and lives through the call.
        let command = unsafe {
            TrackPopupMenu(
                self.menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
                point.x,
                point.y,
                0,
                self.hwnd,
                std::ptr::null(),
            )
        } as usize;
        // SAFETY: this posts WM_NULL to close the menu's message loop reliably.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(self.hwnd, WM_NULL, 0, 0);
        }
        Ok(request_from_menu_command(command))
    }
}

#[cfg(target_os = "windows")]
impl ShellEffect for WindowsTray {
    type Icon = windows_sys::Win32::UI::WindowsAndMessaging::HICON;

    fn load_fallback_icon(&self) -> std::io::Result<Self::Icon> {
        load_fallback_icon()
    }

    fn register_taskbar_created(&self) -> std::io::Result<u32> {
        use windows_sys::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW;

        let name = TASKBAR_CREATED_MESSAGE
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        // SAFETY: name is a NUL-terminated UTF-16 string.
        let message = unsafe { RegisterWindowMessageW(name.as_ptr()) };
        if message == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            // SAFETY: this is the same thread that owns the hidden tray window.
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::ChangeWindowMessageFilterEx(
                    self.hwnd,
                    message,
                    windows_sys::Win32::UI::WindowsAndMessaging::MSGFLT_ALLOW,
                    std::ptr::null_mut(),
                );
            }
            Ok(message)
        }
    }

    fn add_icon(&mut self, icon: &Self::Icon, callback_message: u32) -> std::io::Result<()> {
        if callback_message != CALLBACK_MESSAGE {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "unexpected tray callback message",
            ));
        }
        self.icon = *icon;
        self.icon_present = true;
        let result = self.add_icon();
        if result.is_err() {
            self.icon_present = false;
        }
        result
    }

    fn update_menu(&mut self, menu: &MenuModel) -> std::io::Result<()> {
        self.rebuild_menu(menu)
    }

    fn remove_icon(&mut self) {
        Self::remove_icon(self);
    }

    fn update_icon_after_taskbar_created(&mut self) -> std::io::Result<()> {
        self.rebuild_icon()
    }
}

#[cfg(target_os = "windows")]
impl crate::windows::runtime::TraySurface for WindowsTray {
    fn render(&mut self, model: &MenuModel) -> std::io::Result<()> {
        self.sync(model)
    }
}

#[cfg(target_os = "windows")]
impl Drop for WindowsTray {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyMenu, DestroyWindow};

        self.remove_icon();
        if !self.menu.is_null() {
            // SAFETY: this adapter owns the popup menu and hidden window.
            unsafe {
                DestroyMenu(self.menu);
                DestroyWindow(self.hwnd);
            }
        } else {
            // SAFETY: this adapter owns the hidden window.
            unsafe {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::effects::diagnostics::Diagnostics;

    #[derive(Default)]
    struct Capture {
        icon_loads: usize,
        taskbar_registrations: usize,
        menus: Vec<MenuModel>,
        icon_adds: usize,
        remove_icon: usize,
    }

    struct FakeShell {
        events: Rc<RefCell<Capture>>,
        icon_error: bool,
        registration_error: bool,
        menu_error: bool,
        icon_error_on_add: bool,
        recovery_error: bool,
    }

    impl FakeShell {
        fn working() -> Self {
            Self {
                events: Rc::default(),
                icon_error: false,
                registration_error: false,
                menu_error: false,
                icon_error_on_add: false,
                recovery_error: false,
            }
        }
    }

    impl ShellEffect for FakeShell {
        type Icon = &'static str;

        fn load_fallback_icon(&self) -> std::io::Result<Self::Icon> {
            self.events.borrow_mut().icon_loads += 1;
            if self.icon_error {
                Err(std::io::Error::other("icon failed"))
            } else {
                Ok("IDI_APPLICATION")
            }
        }

        fn register_taskbar_created(&self) -> std::io::Result<u32> {
            self.events.borrow_mut().taskbar_registrations += 1;
            if self.registration_error {
                Err(std::io::Error::other("registration failed"))
            } else {
                Ok(0xC123)
            }
        }

        fn add_icon(&mut self, icon: &Self::Icon, callback: u32) -> std::io::Result<()> {
            assert_eq!(*icon, "IDI_APPLICATION");
            assert_eq!(callback, CALLBACK_MESSAGE);
            self.events.borrow_mut().icon_adds += 1;
            if self.icon_error_on_add {
                Err(std::io::Error::other("tray unavailable"))
            } else {
                Ok(())
            }
        }

        fn update_menu(&mut self, menu: &MenuModel) -> std::io::Result<()> {
            self.events.borrow_mut().menus.push(menu.clone());
            if self.menu_error {
                Err(std::io::Error::other("menu failed"))
            } else {
                Ok(())
            }
        }

        fn remove_icon(&mut self) {
            self.events.borrow_mut().remove_icon += 1;
        }

        fn update_icon_after_taskbar_created(&mut self) -> std::io::Result<()> {
            if self.recovery_error {
                Err(std::io::Error::other("shell unavailable"))
            } else {
                Ok(())
            }
        }
    }

    #[derive(Default)]
    struct RecordingDiagnostics {
        messages: RefCell<Vec<String>>,
    }

    impl Diagnostics for RecordingDiagnostics {
        fn started(&self) {}
        fn stopped(&self) {}
        fn paused(&self) {}
        fn resumed(&self) {}
        fn trigger_registered(&self) {}
        fn trigger_registration_failed(&self, _error: &str) {}
        fn trigger_succeeded(&self, _outcome: crate::application::TriggerOutcome) {}
        fn trigger_skipped(&self, _window: Option<u32>, _reason: &str) {}
        fn window_system_error(&self, _error: &str) {}
        fn control_error(&self, _error: &str) {}
        fn tray_error(&self, error: &str) {
            self.messages.borrow_mut().push(error.into());
        }
        fn autostart_error(&self, _error: &str) {}
    }

    #[test]
    fn menu_contains_exactly_pause_or_resume_autostart_and_quit() {
        let active = MenuModel::new(RunState::Active, false);
        assert_eq!(
            active
                .items
                .iter()
                .map(|item| (item.label, item.checked))
                .collect::<Vec<_>>(),
            [("Pause", false), ("Autostart", false), ("Quit", false)]
        );
        let paused = MenuModel::new(RunState::Paused, true);
        assert_eq!(
            paused
                .items
                .iter()
                .map(|item| (item.label, item.checked))
                .collect::<Vec<_>>(),
            [("Resume", false), ("Autostart", true), ("Quit", false)]
        );
    }

    #[test]
    fn menu_actions_map_to_the_shared_requests() {
        assert_eq!(
            request_for_action(MenuAction::TogglePause, RunState::Active, false),
            Request::Pause
        );
        assert_eq!(
            request_for_action(MenuAction::TogglePause, RunState::Paused, true),
            Request::Resume
        );
        assert_eq!(
            request_for_action(MenuAction::ToggleAutostart, RunState::Active, false),
            Request::Autostart(crate::application::AutostartRequest::On)
        );
        assert_eq!(
            request_for_action(MenuAction::ToggleAutostart, RunState::Active, true),
            Request::Autostart(crate::application::AutostartRequest::Off)
        );
        assert_eq!(
            request_for_action(MenuAction::Quit, RunState::Active, false),
            Request::Quit
        );
    }

    #[test]
    fn startup_uses_the_explicit_fallback_icon_and_initial_service_menu() {
        let mut shell = FakeShell::working();
        let events = Rc::clone(&shell.events);
        let diagnostics = RecordingDiagnostics::default();
        let menu = MenuModel::new(RunState::Paused, true);

        let initialized = initialize_with_effects(&mut shell, &menu, &diagnostics);

        assert_eq!(initialized.outcome, StartupOutcome::Ready);
        assert_eq!(initialized.taskbar_created, 0xC123);
        let captured = events.borrow();
        assert_eq!(captured.icon_loads, 1);
        assert_eq!(captured.icon_adds, 1);
        assert_eq!(captured.menus, [menu]);
        assert!(diagnostics.messages.borrow().is_empty());
    }

    #[test]
    fn initialization_uses_the_actual_autostart_state_from_the_service() {
        struct NoopWindowSystem;
        impl WindowSystem for NoopWindowSystem {
            fn snapshot_current_window(
                &self,
            ) -> Result<Option<crate::system::CurrentWindow>, crate::system::SystemError>
            {
                Ok(None)
            }

            fn work_areas(
                &self,
            ) -> Result<crate::system::WorkAreaSnapshot, crate::system::SystemError> {
                unreachable!()
            }

            fn move_window_keep_size(
                &self,
                _window: u32,
                _target: crate::system::MoveTarget,
            ) -> Result<(), crate::system::SystemError> {
                unreachable!()
            }
        }

        struct EnabledAutostart;
        impl crate::effects::autostart::Autostart for EnabledAutostart {
            fn status(&self) -> Result<bool, crate::effects::autostart::AutostartError> {
                Ok(true)
            }

            fn enable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
                Ok(())
            }

            fn disable(&self) -> Result<(), crate::effects::autostart::AutostartError> {
                Ok(())
            }
        }

        let service = ApplicationService::new(NoopWindowSystem, EnabledAutostart);
        let menu = MenuModel::from_service(&service).expect("status");
        assert_eq!(menu.items[0].label, "Pause");
        assert!(menu.items[1].checked);

        let mut shell = FakeShell::working();
        let events = Rc::clone(&shell.events);
        let diagnostics = RecordingDiagnostics::default();
        assert_eq!(
            initialize_with_effects(&mut shell, &menu, &diagnostics).outcome,
            StartupOutcome::Ready
        );
        assert_eq!(events.borrow().menus, [menu]);
    }

    #[test]
    fn pause_and_autostart_actions_use_the_live_service_state() {
        use crate::effects::autostart::{Autostart, AutostartError};
        use crate::system::{
            CurrentWindow, MoveTarget, SystemError, WindowSystem, WorkAreaSnapshot,
        };
        use std::sync::Mutex;

        struct NoopWindowSystem;
        impl WindowSystem for NoopWindowSystem {
            fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError> {
                Ok(None)
            }

            fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError> {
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

        struct StatefulAutostart(Mutex<bool>);
        impl Autostart for StatefulAutostart {
            fn status(&self) -> Result<bool, AutostartError> {
                Ok(*self.0.lock().expect("autostart lock"))
            }

            fn enable(&self) -> Result<(), AutostartError> {
                *self.0.lock().expect("autostart lock") = true;
                Ok(())
            }

            fn disable(&self) -> Result<(), AutostartError> {
                *self.0.lock().expect("autostart lock") = false;
                Ok(())
            }
        }

        let service =
            ApplicationService::new(NoopWindowSystem, StatefulAutostart(Mutex::new(false)));
        assert_eq!(
            request_from_service(&service, MenuAction::TogglePause).expect("active request"),
            Request::Pause
        );
        service.pause();
        assert_eq!(
            request_from_service(&service, MenuAction::TogglePause).expect("paused request"),
            Request::Resume
        );
        assert_eq!(
            request_from_service(&service, MenuAction::ToggleAutostart).expect("autostart request"),
            Request::Autostart(crate::application::AutostartRequest::On)
        );
        service
            .request(Request::Autostart(crate::application::AutostartRequest::On))
            .expect("enable autostart");
        assert_eq!(
            request_from_service(&service, MenuAction::ToggleAutostart).expect("autostart request"),
            Request::Autostart(crate::application::AutostartRequest::Off)
        );
        assert!(MenuModel::from_service(&service).expect("status").items[1].checked);
    }

    #[test]
    fn tray_initialization_failure_logs_and_degrades() {
        let variants = [
            |_shell: FakeShell| FakeShell {
                icon_error: true,
                ..FakeShell::working()
            },
            |mut shell: FakeShell| {
                shell.registration_error = true;
                shell
            },
            |mut shell: FakeShell| {
                shell.menu_error = true;
                shell
            },
            |mut shell: FakeShell| {
                shell.icon_error_on_add = true;
                shell
            },
        ];
        for make_shell in variants {
            let mut shell = make_shell(FakeShell::working());
            let diagnostics = RecordingDiagnostics::default();
            let initialized = initialize_with_effects(
                &mut shell,
                &MenuModel::new(RunState::Active, false),
                &diagnostics,
            );
            assert_eq!(initialized.outcome, StartupOutcome::Degraded);
            assert_eq!(diagnostics.messages.borrow().len(), 1);
            assert!(diagnostics.messages.borrow()[0].contains("continuing without tray"));
        }
    }

    #[test]
    fn shell_message_classification_only_accepts_registered_taskbar_created() {
        assert_eq!(
            classify_shell_message(0xC123, 0xC123),
            Some(ShellEvent::TaskbarCreated)
        );
        assert_eq!(classify_shell_message(0xC123, 0xC124), None);
        assert_eq!(classify_shell_message(0, 0), None);
    }

    #[test]
    fn recovery_decisions_recreate_only_an_existing_icon() {
        assert_eq!(
            decide_shell_event(0xC123, 0xC123),
            Some(ShellDecision::RecreateIcon)
        );
        assert_eq!(decide_shell_event(0xC123, 0xC124), None);
        assert_eq!(decide_icon_event(0x0202), Some(ShellDecision::OpenMenu));
        assert_eq!(decide_icon_event(0x0205), Some(ShellDecision::OpenMenu));
        assert_eq!(decide_icon_event(0x9999), None);
    }
}
