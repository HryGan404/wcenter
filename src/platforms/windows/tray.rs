//! Native Windows notification-area adapter.

use crate::application::{ApplicationService, Request, Response, RunState};
use crate::system::WindowSystem;

pub const ICON_ID: u32 = 1;
pub const TASKBAR_CREATED_MESSAGE: &str = "TaskbarCreated";
pub const CALLBACK_MESSAGE: u32 = 0x8002;
#[cfg(target_os = "windows")]
pub(super) const REFRESH_ICON_MESSAGE: u32 = 0x8004;
#[cfg(target_os = "windows")]
const OPEN_MENU_MESSAGE: u32 = 0x8003;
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
    pub state: RunState,
    pub items: Vec<MenuItem>,
}

impl MenuModel {
    pub fn new(state: RunState, autostart: bool) -> Self {
        Self {
            state,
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

pub(crate) fn request_from_service<W>(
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
            Response::Status { autostart, .. } => Ok(Request::Autostart(if autostart {
                crate::application::AutostartRequest::Off
            } else {
                crate::application::AutostartRequest::On
            })),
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

#[cfg(target_os = "windows")]
fn command_for_action(action: MenuAction) -> usize {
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

fn classify_icon_callback(event: u32) -> Option<ShellEvent> {
    // NIN_SELECT, NIN_KEYSELECT, left/right button up and WM_CONTEXTMENU.
    // Balloon and hover notifications must never open a menu.
    matches!(event, 0x0400 | 0x0401 | 0x0202 | 0x0205 | 0x007B)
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

pub trait ShellEffect {
    type Icon;

    fn load_tray_icon(&self) -> std::io::Result<Self::Icon>;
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

    fn load_tray_icon(&self) -> std::io::Result<Self::Icon> {
        (**self).load_tray_icon()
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

#[cfg(any(target_os = "windows", test))]
fn initialize_with_effects<E, D>(
    effects: &mut E,
    initial_model: &MenuModel,
    diagnostics: &D,
) -> Option<u32>
where
    E: ShellEffect,
    D: crate::effects::diagnostics::Diagnostics + ?Sized,
{
    let icon = match effects.load_tray_icon() {
        Ok(icon) => icon,
        Err(error) => {
            effects.remove_icon();
            diagnostics.tray_error(&format!(
                "failed to load wcenter icon; continuing without tray: {error}"
            ));
            return None;
        }
    };
    let taskbar_created = match effects.register_taskbar_created() {
        Ok(message) if message != 0 => message,
        Ok(_) => {
            diagnostics
                .tray_error("TaskbarCreated registration returned zero; continuing without tray");
            return None;
        }
        Err(error) => {
            diagnostics.tray_error(&format!(
                "failed to register TaskbarCreated; continuing without tray: {error}"
            ));
            return None;
        }
    };
    if let Err(error) = effects.update_menu(initial_model) {
        diagnostics.tray_error(&format!(
            "failed to build the tray menu; continuing without tray: {error}"
        ));
        return None;
    }
    if let Err(error) = effects.add_icon(&icon, CALLBACK_MESSAGE) {
        effects.remove_icon();
        diagnostics.tray_error(&format!(
            "failed to add the notification-area icon; continuing without tray: {error}"
        ));
        return None;
    }
    Some(taskbar_created)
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
    initialize_with_effects(&mut tray, initial_model, diagnostics).map(|message| (tray, message))
}

#[cfg(target_os = "windows")]
fn tray_resource() -> usize {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows_sys::core::w;

    // The taskbar follows SystemUsesLightTheme independently of app windows.
    let mut light = 0u32;
    let mut size = std::mem::size_of_val(&light) as u32;
    // SAFETY: both strings are NUL-terminated and the output holds one DWORD.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut light as *mut u32).cast(),
            &mut size,
        )
    };
    match (status, light) {
        (0, 0) => 3, // white
        (0, 1) => 2, // graphite
        _ => 1,      // neutral application icon
    }
}

#[cfg(target_os = "windows")]
fn load_tray_icon() -> std::io::Result<windows_sys::Win32::UI::WindowsAndMessaging::HICON> {
    load_icon_resource(tray_resource())
}

#[cfg(target_os = "windows")]
fn load_icon_resource(
    resource: usize,
) -> std::io::Result<windows_sys::Win32::UI::WindowsAndMessaging::HICON> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, IMAGE_ICON, LR_SHARED, LoadImageW, SM_CXSMICON, SM_CYSMICON,
    };

    // SAFETY: MAKEINTRESOURCE identifies an embedded group in this executable.
    // LR_SHARED keeps ownership with user32 across theme changes.
    let icon = unsafe {
        LoadImageW(
            GetModuleHandleW(std::ptr::null()),
            resource as *const u16,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        )
    };
    if icon.is_null() {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(icon)
    }
}

#[cfg(target_os = "windows")]
pub struct WindowsTray {
    hwnd: windows_sys::Win32::Foundation::HWND,
    menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
    current_menu: Option<MenuModel>,
    tooltip_state: Option<RunState>,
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
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                GWLP_USERDATA, GetWindowLongPtrW, PostMessageW, SetWindowLongPtrW,
            };
            if matches!(
                message,
                windows_sys::Win32::UI::WindowsAndMessaging::WM_SETTINGCHANGE
                    | windows_sys::Win32::UI::WindowsAndMessaging::WM_THEMECHANGED
            ) {
                // Read the current run state on the owning loop after the broadcast.
                // SAFETY: the message targets this window and carries no pointers.
                unsafe {
                    PostMessageW(hwnd, REFRESH_ICON_MESSAGE, 0, 0);
                }
                return 0;
            }
            if message == CALLBACK_MESSAGE {
                // Sent callbacks bypass GetMessageW. Queue the menu outside the
                // window procedure so we never block Explorer in TrackPopupMenu.
                if classify_icon_callback(lparam as u32 & 0xffff).is_some() {
                    // SAFETY: only this window's thread uses its userdata. Keep
                    // the flag set through the menu's nested message pump to
                    // coalesce button-up and selection events for one click.
                    unsafe {
                        if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 0
                            && PostMessageW(hwnd, OPEN_MENU_MESSAGE, wparam, lparam) != 0
                        {
                            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
                        }
                    }
                }
                return 0;
            }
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
            menu: ptr::null_mut(),
            current_menu: None,
            tooltip_state: None,
        })
    }

    pub fn hwnd(&self) -> windows_sys::Win32::Foundation::HWND {
        self.hwnd
    }

    pub fn callback_message(&self) -> u32 {
        OPEN_MENU_MESSAGE
    }

    pub fn sync(&mut self, model: &MenuModel) -> std::io::Result<()> {
        use windows_sys::Win32::UI::Shell::{NIM_MODIFY, Shell_NotifyIconW};

        if self.current_menu.as_ref() != Some(model) {
            self.rebuild_menu(model)?;
        }
        if self.tooltip_state.is_some_and(|state| state != model.state) {
            let data = Self::tooltip_data(self.hwnd, model.state);
            // SAFETY: the window owns this icon and the tooltip is NUL-terminated.
            if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            self.tooltip_state = Some(model.state);
        }
        Ok(())
    }

    pub(super) fn refresh_icon(&self) -> std::io::Result<()> {
        use windows_sys::Win32::UI::Shell::{NIM_MODIFY, Shell_NotifyIconW};

        let Some(menu) = &self.current_menu else {
            return Ok(());
        };
        let data = Self::icon_data(self.hwnd, menu.state, load_tray_icon()?);
        // SAFETY: the shared icon and inline tooltip are valid throughout the call.
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    fn icon_data(
        hwnd: windows_sys::Win32::Foundation::HWND,
        state: RunState,
        icon: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
    ) -> windows_sys::Win32::UI::Shell::NOTIFYICONDATAW {
        let mut data = Self::tooltip_data(hwnd, state);
        data.uFlags |= windows_sys::Win32::UI::Shell::NIF_ICON;
        data.hIcon = icon;
        data
    }

    fn tooltip_data(
        hwnd: windows_sys::Win32::Foundation::HWND,
        state: RunState,
    ) -> windows_sys::Win32::UI::Shell::NOTIFYICONDATAW {
        use windows_sys::Win32::UI::Shell::{NIF_SHOWTIP, NIF_TIP, NOTIFYICONDATAW};

        let status = match state {
            RunState::Active => "Listening",
            RunState::Paused => "Paused",
        };
        let text = format!(
            "Wcenter v{}\r\n{status} ({})",
            env!("CARGO_PKG_VERSION"),
            crate::application::TRIGGER_LABEL
        );
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: ICON_ID,
            // Version 4 icons must opt in to the standard shell tooltip.
            uFlags: NIF_TIP | NIF_SHOWTIP,
            ..Default::default()
        };
        for (target, value) in data.szTip.iter_mut().zip(text.encode_utf16()) {
            *target = value;
        }
        data
    }

    fn add_icon(
        &mut self,
        icon: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
    ) -> std::io::Result<()> {
        use windows_sys::Win32::UI::Shell::{
            NIF_MESSAGE, NIM_ADD, NIM_SETVERSION, NOTIFYICON_VERSION_4, Shell_NotifyIconW,
        };

        let state = self
            .current_menu
            .as_ref()
            .ok_or_else(|| std::io::Error::other("cannot add the tray icon without a menu"))?
            .state;
        let mut data = Self::icon_data(self.hwnd, state, icon);
        data.uFlags |= NIF_MESSAGE;
        data.uCallbackMessage = CALLBACK_MESSAGE;
        // SAFETY: NOTIFYICONDATAW is initialized and NUL-terminated in szTip.
        if unsafe { Shell_NotifyIconW(NIM_ADD, &data) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: the same icon identifies the item being versioned.
        unsafe {
            Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        self.tooltip_state = Some(state);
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
        self.tooltip_state = None;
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

    pub fn choose_action(&mut self) -> std::io::Result<Option<MenuAction>> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GWLP_USERDATA, SetWindowLongPtrW};

        let result = self.show_menu();
        // SAFETY: the tray still owns the window, including after cancellation or error.
        unsafe { SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0) };
        result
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
        Ok(match command {
            PAUSE_COMMAND => Some(MenuAction::TogglePause),
            AUTOSTART_COMMAND => Some(MenuAction::ToggleAutostart),
            QUIT_COMMAND => Some(MenuAction::Quit),
            _ => None,
        })
    }
}

#[cfg(target_os = "windows")]
impl ShellEffect for WindowsTray {
    type Icon = windows_sys::Win32::UI::WindowsAndMessaging::HICON;

    fn load_tray_icon(&self) -> std::io::Result<Self::Icon> {
        load_tray_icon()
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
        self.add_icon(*icon)
    }

    fn update_menu(&mut self, menu: &MenuModel) -> std::io::Result<()> {
        self.rebuild_menu(menu)
    }

    fn remove_icon(&mut self) {
        Self::remove_icon(self);
    }

    fn update_icon_after_taskbar_created(&mut self) -> std::io::Result<()> {
        self.remove_icon();
        self.add_icon(load_tray_icon()?)
    }
}

#[cfg(target_os = "windows")]
impl crate::platforms::windows::runtime::TraySurface for WindowsTray {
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
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use crate::effects::diagnostics::Diagnostics;

    #[cfg(target_os = "windows")]
    #[test]
    fn executable_includes_application_and_both_tray_icons() {
        for resource in 1..=3 {
            load_icon_resource(resource).expect("load embedded Aperture icon");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "requires an interactive Explorer notification area"]
    fn shell_accepts_tooltip_updates_across_pause_recreation_and_resume() {
        let mut tray = WindowsTray::create("tooltip-test").unwrap();
        let active = MenuModel::new(RunState::Active, false);
        tray.update_menu(&active).unwrap();
        let icon = tray.load_tray_icon().unwrap();
        ShellEffect::add_icon(&mut tray, &icon, CALLBACK_MESSAGE).unwrap();
        tray.refresh_icon().unwrap();
        assert_eq!(tray.tooltip_state, Some(RunState::Active));
        tray.sync(&MenuModel::new(RunState::Paused, false)).unwrap();
        tray.refresh_icon().unwrap();
        assert_eq!(tray.tooltip_state, Some(RunState::Paused));
        tray.update_icon_after_taskbar_created().unwrap();
        assert_eq!(tray.tooltip_state, Some(RunState::Paused));
        tray.sync(&active).unwrap();
        assert_eq!(tray.tooltip_state, Some(RunState::Active));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn theme_refresh_preserves_standard_tooltip_in_both_states() {
        use windows_sys::Win32::UI::Shell::NIF_ICON;
        let hwnd = std::ptr::null_mut();
        let icon = std::ptr::dangling_mut();
        for state in [RunState::Active, RunState::Paused] {
            let refresh = WindowsTray::icon_data(hwnd, state, icon);
            let tip = WindowsTray::tooltip_data(hwnd, state);
            assert_eq!(refresh.uFlags, tip.uFlags | NIF_ICON);
            assert_eq!(refresh.szTip, tip.szTip);
            assert_eq!(refresh.hIcon, icon);
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn standard_tooltip_identifies_the_app_and_current_hotkey_state() {
        use windows_sys::Win32::UI::Shell::{NIF_SHOWTIP, NIF_TIP};

        for (state, expected) in [
            (RunState::Active, "Listening (Ctrl+Alt+C)"),
            (RunState::Paused, "Paused (Ctrl+Alt+C)"),
        ] {
            let data = WindowsTray::tooltip_data(std::ptr::null_mut(), state);
            assert_eq!(data.uFlags, NIF_TIP | NIF_SHOWTIP);
            let end = data.szTip.iter().position(|&ch| ch == 0).unwrap();
            let text = String::from_utf16(&data.szTip[..end]).unwrap();
            let title = concat!("Wcenter v", env!("CARGO_PKG_VERSION"));
            assert_eq!(text.lines().collect::<Vec<_>>(), [title, expected]);
        }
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
    fn tray_requests_reflect_live_pause_and_autostart_state() {
        use crate::effects::autostart::{Autostart, AutostartError};
        use crate::platforms::windows::test_support::NoopWindowSystem;
        use std::sync::Mutex;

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

    #[derive(Default)]
    struct TestDiagnostics(RefCell<Vec<String>>);

    impl Diagnostics for TestDiagnostics {
        fn started(&self) {}
        fn stopped(&self) {}
        fn paused(&self) {}
        fn resumed(&self) {}
        fn trigger_registered(&self) {}
        fn trigger_registration_failed(&self, _error: &str) {}
        fn trigger_succeeded(&self, _outcome: crate::application::TriggerOutcome) {}
        fn trigger_skipped(&self, _window: Option<usize>, _reason: &str) {}
        fn window_system_error(&self, _error: &str) {}
        fn control_error(&self, _error: &str) {}
        fn tray_error(&self, error: &str) {
            self.0.borrow_mut().push(error.into());
        }
        fn autostart_error(&self, _error: &str) {}
    }

    struct TestShell {
        fail: Option<&'static str>,
        icon_removed: Rc<Cell<bool>>,
    }

    impl ShellEffect for TestShell {
        type Icon = ();

        fn load_tray_icon(&self) -> std::io::Result<Self::Icon> {
            if self.fail == Some("icon") {
                Err(std::io::Error::other("icon unavailable"))
            } else {
                Ok(())
            }
        }

        fn register_taskbar_created(&self) -> std::io::Result<u32> {
            if self.fail == Some("register") {
                Err(std::io::Error::other("registration unavailable"))
            } else {
                Ok(0xC123)
            }
        }

        fn add_icon(&mut self, _icon: &Self::Icon, _callback_message: u32) -> std::io::Result<()> {
            if self.fail == Some("add") {
                Err(std::io::Error::other("shell unavailable"))
            } else {
                Ok(())
            }
        }

        fn update_menu(&mut self, _menu: &MenuModel) -> std::io::Result<()> {
            if self.fail == Some("menu") {
                Err(std::io::Error::other("menu unavailable"))
            } else {
                Ok(())
            }
        }

        fn remove_icon(&mut self) {
            self.icon_removed.set(true);
        }

        fn update_icon_after_taskbar_created(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn tray_initialization_is_either_ready_or_degrades_safely() {
        let model = MenuModel::new(RunState::Active, false);
        for failure in [
            None,
            Some("icon"),
            Some("register"),
            Some("menu"),
            Some("add"),
        ] {
            let icon_removed = Rc::new(Cell::new(false));
            let mut shell = TestShell {
                fail: failure,
                icon_removed: Rc::clone(&icon_removed),
            };
            let diagnostics = TestDiagnostics::default();

            let result = initialize_with_effects(&mut shell, &model, &diagnostics);

            assert_eq!(result.is_some(), failure.is_none(), "{failure:?}");
            assert_eq!(
                icon_removed.get(),
                matches!(failure, Some("icon" | "add")),
                "{failure:?}"
            );
            assert_eq!(
                diagnostics.0.borrow().len(),
                usize::from(failure.is_some()),
                "{failure:?}"
            );
        }
    }

    #[test]
    fn shell_events_distinguish_taskbar_recovery_from_icon_activation_only() {
        assert_eq!(
            shell_event(0xC123, 0xC123, 7, CALLBACK_MESSAGE, 7, 0),
            Some(ShellEvent::TaskbarCreated)
        );
        assert_eq!(
            shell_event(CALLBACK_MESSAGE, 0xC123, 7, CALLBACK_MESSAGE, 7, 0x0202),
            Some(ShellEvent::IconCallback(0x0202))
        );
        assert_eq!(
            shell_event(CALLBACK_MESSAGE, 0xC123, 7, CALLBACK_MESSAGE, 7, 1),
            None
        );
        assert_eq!(
            shell_event(CALLBACK_MESSAGE, 0xC123, 8, CALLBACK_MESSAGE, 7, 2),
            None
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn sent_icon_activations_reach_the_runtime_queue() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            MSG, PM_REMOVE, PeekMessageW, SendMessageW, WM_CONTEXTMENU, WM_LBUTTONUP, WM_RBUTTONUP,
        };

        for event in [WM_LBUTTONUP, WM_RBUTTONUP, WM_CONTEXTMENU, 0x400, 0x401] {
            let tray = WindowsTray::create("callback-test").unwrap();
            let callback = tray.callback_message();
            let packed = ((ICON_ID << 16) | event) as isize;
            let mut message = MSG::default();
            // SAFETY: the test owns the window and only sends scalar shell parameters.
            unsafe {
                SendMessageW(tray.hwnd(), CALLBACK_MESSAGE, 0, 0x404);
                SendMessageW(tray.hwnd(), CALLBACK_MESSAGE, 0, packed);
                SendMessageW(tray.hwnd(), CALLBACK_MESSAGE, 0, packed);
                assert_ne!(
                    PeekMessageW(&mut message, tray.hwnd(), callback, callback, PM_REMOVE),
                    0,
                    "missing activation {event:#x}"
                );
            }
            assert_eq!(
                shell_event(
                    message.message,
                    0,
                    tray.hwnd() as usize,
                    callback,
                    message.hwnd as usize,
                    message.lParam,
                ),
                Some(ShellEvent::IconCallback(event))
            );
            // SAFETY: consume only this window's private menu messages.
            assert_eq!(
                unsafe { PeekMessageW(&mut message, tray.hwnd(), callback, callback, PM_REMOVE) },
                0
            );
        }
    }
}
