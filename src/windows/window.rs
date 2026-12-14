//! Native Windows window facts translated into the shared window-system port.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::application::{Point, Rect};
#[cfg(target_os = "windows")]
use crate::system::IntegrityRelation;
#[cfg(target_os = "windows")]
use crate::system::WindowShell;
use crate::system::{
    CurrentWindow, Eligibility, FrameExtents, MoveTarget, NativeWindowFacts, SystemError,
    WindowSystem, WorkAreaCandidate, WorkAreaSnapshot, WorkAreaSource, classify_application,
};

pub struct WindowsWindowSystem<N> {
    native: N,
    handles: Mutex<HashMap<u32, ObservedWindow>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ObservedWindow {
    handle: NativeWindowHandle,
    extended_frame_origin: Point,
    window_rect_origin: Point,
}

impl<N> WindowsWindowSystem<N> {
    pub fn new(native: N) -> Self {
        Self {
            native,
            handles: Mutex::new(HashMap::new()),
        }
    }
}

impl<N: WindowsNative> WindowSystem for WindowsWindowSystem<N> {
    fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError> {
        let Some(facts) = self
            .native
            .foreground_window()
            .map_err(|error| SystemError::WindowSystem(error.0))?
        else {
            return Ok(None);
        };
        let eligibility = classify_application(&facts.state);
        let identity = facts.identity;
        if let Eligibility::Ineligible(_) = eligibility {
            self.handles
                .lock()
                .expect("Windows window-handle registry poisoned")
                .insert(
                    facts.handle,
                    ObservedWindow {
                        handle: identity,
                        extended_frame_origin: Point { x: 0, y: 0 },
                        window_rect_origin: Point { x: 0, y: 0 },
                    },
                );
            return Ok(Some(CurrentWindow {
                window: facts.handle,
                eligibility,
                client_geometry: Rect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
                outer_geometry: Rect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
                frame_extents: FrameExtents::default(),
            }));
        }
        let outer_geometry = self
            .native
            .extended_frame_bounds(identity)
            .map_err(|error| SystemError::WindowSystem(error.0))?;
        let window_rect = self
            .native
            .window_rect(identity)
            .map_err(|error| SystemError::WindowSystem(error.0))?;
        self.handles
            .lock()
            .expect("Windows window-handle registry poisoned")
            .insert(
                facts.handle,
                ObservedWindow {
                    handle: identity,
                    extended_frame_origin: Point {
                        x: outer_geometry.x,
                        y: outer_geometry.y,
                    },
                    window_rect_origin: Point {
                        x: window_rect.x,
                        y: window_rect.y,
                    },
                },
            );
        Ok(Some(CurrentWindow {
            window: facts.handle,
            eligibility,
            client_geometry: Rect {
                x: outer_geometry.x,
                y: outer_geometry.y,
                width: outer_geometry.width,
                height: outer_geometry.height,
            },
            outer_geometry,
            frame_extents: FrameExtents::default(),
        }))
    }

    fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError> {
        let candidates = self
            .native
            .work_areas()
            .map_err(|error| SystemError::WindowSystem(error.0))?;
        let primary_index = candidates
            .iter()
            .find(|candidate| candidate.primary)
            .map(|candidate| candidate.display_id);
        Ok(WorkAreaSnapshot {
            candidates: candidates
                .into_iter()
                .map(|candidate| WorkAreaCandidate {
                    index: candidate.display_id,
                    rect: candidate.rect,
                })
                .collect(),
            primary_index,
            source: WorkAreaSource::WindowsMonitor,
            source_fallback: None,
            diagnostics: Vec::new(),
        })
    }

    fn move_window_keep_size(&self, window: u32, target: MoveTarget) -> Result<(), SystemError> {
        let observed = self
            .handles
            .lock()
            .expect("Windows window-handle registry poisoned")
            .get(&window)
            .copied()
            .ok_or_else(|| {
                SystemError::WindowSystem(format!(
                    "window handle {window} was not observed in the current snapshot"
                ))
            })?;
        let adjusted = windows_window_rect_target(
            target,
            observed.extended_frame_origin,
            observed.window_rect_origin,
        )
        .map_err(|error| SystemError::WindowSystem(error.0))?;
        self.native
            .place_window(observed.handle, adjusted)
            .map_err(|error| SystemError::WindowSystem(error.0))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeError(pub String);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NativeWindowPosition {
    pub(crate) x: i32,
    pub(crate) y: i32,
}

fn windows_window_rect_target(
    target: MoveTarget,
    extended_frame_origin: Point,
    window_rect_origin: Point,
) -> Result<NativeWindowPosition, NativeError> {
    let offset_x = i64::from(extended_frame_origin.x) - i64::from(window_rect_origin.x);
    let offset_y = i64::from(extended_frame_origin.y) - i64::from(window_rect_origin.y);
    Ok(NativeWindowPosition {
        x: i32::try_from(i64::from(target.outer_x) - offset_x).map_err(|_| {
            NativeError("SetWindowPos target x is outside the supported range".into())
        })?,
        y: i32::try_from(i64::from(target.outer_y) - offset_y).map_err(|_| {
            NativeError("SetWindowPos target y is outside the supported range".into())
        })?,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeForegroundWindow {
    pub handle: u32,
    pub identity: NativeWindowHandle,
    pub state: NativeWindowFacts,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeWorkArea {
    pub display_id: usize,
    pub rect: Rect,
    pub primary: bool,
}

pub(crate) trait WindowsNative: Send + Sync {
    fn foreground_window(&self) -> Result<Option<NativeForegroundWindow>, NativeError>;
    fn extended_frame_bounds(&self, window: NativeWindowHandle) -> Result<Rect, NativeError>;
    fn window_rect(&self, window: NativeWindowHandle) -> Result<Rect, NativeError>;
    fn work_areas(&self) -> Result<Vec<NativeWorkArea>, NativeError>;
    fn place_window(
        &self,
        window: NativeWindowHandle,
        target: NativeWindowPosition,
    ) -> Result<(), NativeError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeWindowHandle(pub usize);

#[cfg(target_os = "windows")]
impl From<windows_sys::Win32::Foundation::HWND> for NativeWindowHandle {
    fn from(hwnd: windows_sys::Win32::Foundation::HWND) -> Self {
        Self(hwnd as usize)
    }
}

#[derive(Default)]
pub struct WindowHandleMap {
    ids: HashMap<usize, u32>,
    next: u32,
}

impl WindowHandleMap {
    pub fn get(&mut self, window: usize) -> u32 {
        if let Some(id) = self.ids.get(&window) {
            return *id;
        }
        if self.next == 0 {
            self.next = 1;
        }
        while self.ids.values().any(|id| *id == self.next) {
            self.next = self.next.wrapping_add(1);
            if self.next == 0 {
                self.next = 1;
            }
        }
        let id = self.next;
        self.ids.insert(window, id);
        self.next = self.next.wrapping_add(1);
        id
    }
}

#[cfg(target_os = "windows")]
pub struct Win32Native {
    handles: Mutex<WindowHandleMap>,
}

#[cfg(target_os = "windows")]
pub struct ControlOnlyNative;

#[cfg(target_os = "windows")]
pub enum RuntimeNative {
    Win32(Win32Native),
    ControlOnly(ControlOnlyNative),
}

#[cfg(target_os = "windows")]
impl RuntimeNative {
    pub fn new(control_only: bool) -> Result<Self, NativeError> {
        if control_only {
            Ok(Self::ControlOnly(ControlOnlyNative))
        } else {
            Win32Native::new().map(Self::Win32)
        }
    }
}

#[cfg(target_os = "windows")]
impl WindowsNative for RuntimeNative {
    fn foreground_window(&self) -> Result<Option<NativeForegroundWindow>, NativeError> {
        match self {
            Self::Win32(native) => native.foreground_window(),
            Self::ControlOnly(native) => native.foreground_window(),
        }
    }

    fn extended_frame_bounds(&self, window: NativeWindowHandle) -> Result<Rect, NativeError> {
        match self {
            Self::Win32(native) => native.extended_frame_bounds(window),
            Self::ControlOnly(native) => native.extended_frame_bounds(window),
        }
    }

    fn window_rect(&self, window: NativeWindowHandle) -> Result<Rect, NativeError> {
        match self {
            Self::Win32(native) => native.window_rect(window),
            Self::ControlOnly(native) => native.window_rect(window),
        }
    }

    fn work_areas(&self) -> Result<Vec<NativeWorkArea>, NativeError> {
        match self {
            Self::Win32(native) => native.work_areas(),
            Self::ControlOnly(native) => native.work_areas(),
        }
    }

    fn place_window(
        &self,
        window: NativeWindowHandle,
        target: NativeWindowPosition,
    ) -> Result<(), NativeError> {
        match self {
            Self::Win32(native) => native.place_window(window, target),
            Self::ControlOnly(native) => native.place_window(window, target),
        }
    }
}

#[cfg(target_os = "windows")]
impl WindowsNative for ControlOnlyNative {
    fn foreground_window(&self) -> Result<Option<NativeForegroundWindow>, NativeError> {
        Ok(None)
    }

    fn extended_frame_bounds(&self, _window: NativeWindowHandle) -> Result<Rect, NativeError> {
        Err(NativeError(
            "control-only runtime has no window geometry".into(),
        ))
    }

    fn window_rect(&self, _window: NativeWindowHandle) -> Result<Rect, NativeError> {
        Err(NativeError(
            "control-only runtime has no window geometry".into(),
        ))
    }

    fn work_areas(&self) -> Result<Vec<NativeWorkArea>, NativeError> {
        Err(NativeError("control-only runtime has no work areas".into()))
    }

    fn place_window(
        &self,
        _window: NativeWindowHandle,
        _target: NativeWindowPosition,
    ) -> Result<(), NativeError> {
        Err(NativeError(
            "control-only runtime cannot place windows".into(),
        ))
    }
}

#[cfg(target_os = "windows")]
impl Win32Native {
    pub fn new() -> Result<Self, NativeError> {
        use windows_sys::Win32::UI::HiDpi::{
            AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            GetThreadDpiAwarenessContext, SetProcessDpiAwarenessContext,
        };

        // SAFETY: this process-wide setting is made before any app window exists.
        let enabled =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if enabled == 0 {
            // The embedded manifest may have established this context already.
            let already_aware = unsafe {
                AreDpiAwarenessContextsEqual(
                    GetThreadDpiAwarenessContext(),
                    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                )
            } != 0;
            if already_aware {
                return Ok(Self {
                    handles: Mutex::new(WindowHandleMap::default()),
                });
            }
            return Err(win32_error("enable Per-Monitor V2 DPI awareness"));
        }
        Ok(Self {
            handles: Mutex::new(WindowHandleMap::default()),
        })
    }
}

#[cfg(target_os = "windows")]
impl WindowsNative for Win32Native {
    fn foreground_window(&self) -> Result<Option<NativeForegroundWindow>, NativeError> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetForegroundWindow,
            GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_CAPTION,
            WS_CHILD, WS_EX_DLGMODALFRAME, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        };

        // SAFETY: GetForegroundWindow has no pointer preconditions.
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return Ok(None);
        }
        // SAFETY: all queries accept the HWND returned above; failures are
        // interpreted conservatively as ineligible window facts.
        unsafe {
            let root = GetAncestor(hwnd, GA_ROOT);
            let top_level = root == hwnd;
            let mut process_id = 0;
            GetWindowThreadProcessId(hwnd, &mut process_id);
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let extended_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let owner = windows_sys::Win32::UI::WindowsAndMessaging::GetWindow(hwnd, GW_OWNER);
            let cloaked = is_dwm_cloaked(hwnd);
            let class = class_name(hwnd);
            let shell = shell_window_class(hwnd, &class);
            let current_process = process_id == std::process::id();
            let same_session = process_id != 0 && same_session_as_current(process_id);
            let integrity = process_integrity_relation(process_id);
            let window_rect = query_window_rect(hwnd).ok();
            let outer_frame = extended_frame_bounds(hwnd).ok();
            let monitor = monitor_rect(hwnd);
            let maximized = windows_sys::Win32::UI::WindowsAndMessaging::IsZoomed(hwnd) != 0;
            let handle = self
                .handles
                .lock()
                .expect("Win32 window-handle map poisoned")
                .get(hwnd as usize);
            Ok(Some(NativeForegroundWindow {
                handle,
                identity: hwnd.into(),
                state: NativeWindowFacts {
                    current_process,
                    visible: IsWindowVisible(hwnd) != 0,
                    cloaked,
                    top_level: top_level && style & WS_CHILD == 0,
                    nonzero_size: window_rect.is_some_and(|rect| rect.width > 0 && rect.height > 0),
                    frameless: style & WS_CAPTION != WS_CAPTION,
                    minimized: IsIconic(hwnd) != 0,
                    maximized,
                    outer_frame,
                    monitor,
                    owned: !owner.is_null(),
                    tool_window: extended_style & WS_EX_TOOLWINDOW != 0,
                    no_activate: extended_style & WS_EX_NOACTIVATE != 0,
                    dialog: extended_style & WS_EX_DLGMODALFRAME != 0
                        || class.eq_ignore_ascii_case("#32770"),
                    shell,
                    same_session,
                    integrity,
                },
            }))
        }
    }

    fn extended_frame_bounds(&self, window: NativeWindowHandle) -> Result<Rect, NativeError> {
        extended_frame_bounds(decode_window(window))
    }

    fn window_rect(&self, window: NativeWindowHandle) -> Result<Rect, NativeError> {
        query_window_rect(decode_window(window))
    }

    fn work_areas(&self) -> Result<Vec<NativeWorkArea>, NativeError> {
        use std::ptr;

        use windows_sys::Win32::Foundation::{LPARAM, RECT};
        use windows_sys::Win32::Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

        unsafe extern "system" fn collect(
            monitor: HMONITOR,
            _device_context: HDC,
            _monitor_rect: *mut RECT,
            data: LPARAM,
        ) -> windows_sys::core::BOOL {
            let areas = unsafe { &mut *(data as *mut Vec<NativeWorkArea>) };
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
                return 0;
            }
            let Some(rect) = from_rect(info.rcWork) else {
                return 0;
            };
            areas.push(NativeWorkArea {
                display_id: monitor as usize,
                rect,
                primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
            1
        }

        let mut areas = Vec::<NativeWorkArea>::new();
        // SAFETY: the callback pushes plain data and receives a Vec pointer
        // whose lifetime covers the synchronous enumeration.
        let result = unsafe {
            EnumDisplayMonitors(
                ptr::null_mut(),
                ptr::null(),
                Some(collect),
                &mut areas as *mut Vec<NativeWorkArea> as LPARAM,
            )
        };
        if result == 0 {
            return Err(win32_error("enumerate displays with GetMonitorInfoW"));
        }
        if areas.is_empty() {
            return Err(NativeError("GetMonitorInfoW returned no Work areas".into()));
        }
        areas.sort_by_key(|area| area.display_id);
        Ok(areas)
    }

    fn place_window(
        &self,
        window: NativeWindowHandle,
        target: NativeWindowPosition,
    ) -> Result<(), NativeError> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
        };

        // SAFETY: the HWND came from the same fresh native snapshot. The
        // asynchronous flag avoids waiting for an unresponsive target thread.
        let result = unsafe {
            SetWindowPos(
                decode_window(window),
                std::ptr::null_mut(),
                target.x,
                target.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            )
        };
        if result == 0 {
            return Err(win32_error("submit SetWindowPos"));
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn extended_frame_bounds(hwnd: windows_sys::Win32::Foundation::HWND) -> Result<Rect, NativeError> {
    use std::mem::size_of;

    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};

    let mut bounds = RECT::default();
    // SAFETY: bounds points to a correctly sized RECT and the HWND came
    // from the current native snapshot.
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut bounds as *mut RECT as *mut _,
            size_of::<RECT>() as u32,
        )
    };
    if result < 0 {
        return Err(NativeError(format!(
            "DWM extended frame bounds unavailable (HRESULT 0x{result:08X})"
        )));
    }
    from_rect(bounds).ok_or_else(|| {
        NativeError("DWM extended frame bounds are outside the supported range".into())
    })
}

#[cfg(target_os = "windows")]
fn decode_window(window: NativeWindowHandle) -> windows_sys::Win32::Foundation::HWND {
    window.0 as windows_sys::Win32::Foundation::HWND
}

#[cfg(target_os = "windows")]
fn from_rect(rect: windows_sys::Win32::Foundation::RECT) -> Option<Rect> {
    Some(Rect {
        x: rect.left,
        y: rect.top,
        width: u32::try_from(rect.right.checked_sub(rect.left)?).ok()?,
        height: u32::try_from(rect.bottom.checked_sub(rect.top)?).ok()?,
    })
}

#[cfg(target_os = "windows")]
fn class_name(hwnd: windows_sys::Win32::Foundation::HWND) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;

    let mut buffer = [0u16; 256];
    let length = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

#[cfg(target_os = "windows")]
fn is_dwm_cloaked(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use std::mem::size_of;

    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};

    let mut cloaked = 0u32;
    // SAFETY: cloaked points at a DWORD and the HWND comes from the foreground query.
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            &mut cloaked as *mut u32 as *mut _,
            size_of::<u32>() as u32,
        )
    };
    result >= 0 && cloaked != 0
}

#[cfg(target_os = "windows")]
fn shell_window_class(hwnd: windows_sys::Win32::Foundation::HWND, class: &str) -> WindowShell {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetShellWindow;

    classify_shell_window_class(class, hwnd == unsafe { GetShellWindow() })
}

#[cfg(target_os = "windows")]
fn classify_shell_window_class(class: &str, is_shell_window: bool) -> WindowShell {
    if is_shell_window
        || [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "NotifyIconOverflowWindow",
            "Windows.UI.Core.CoreWindow",
            "Windows.UI.Composition.DesktopWindowContentBridge",
        ]
        .iter()
        .any(|candidate| class.eq_ignore_ascii_case(candidate))
    {
        WindowShell::SystemUi
    } else if ["CabinetWClass", "ExploreWClass", "DirectUIHWND"]
        .iter()
        .any(|candidate| class.eq_ignore_ascii_case(candidate))
    {
        WindowShell::ExplorerFile
    } else if ["ApplicationFrameWindow"]
        .iter()
        .any(|candidate| class.eq_ignore_ascii_case(candidate))
    {
        WindowShell::UwpWinUi
    } else {
        WindowShell::Application
    }
}

#[cfg(target_os = "windows")]
fn query_window_rect(hwnd: windows_sys::Win32::Foundation::HWND) -> Result<Rect, NativeError> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;

    let mut bounds = RECT::default();
    // SAFETY: bounds points to a RECT and the HWND comes from the current
    // foreground snapshot or the observed window registry.
    let result = unsafe { GetWindowRect(hwnd, &mut bounds) };
    if result == 0 {
        return Err(win32_error("query the Win32 window rectangle"));
    }
    from_rect(bounds)
        .ok_or_else(|| NativeError("Win32 window rectangle is outside the supported range".into()))
}

#[cfg(target_os = "windows")]
fn monitor_rect(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<Rect> {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };

    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_null() {
        return None;
    }
    let result = unsafe { GetMonitorInfoW(monitor, &mut info) };
    (result != 0).then(|| from_rect(info.rcMonitor)).flatten()
}

#[cfg(target_os = "windows")]
fn same_session_as_current(process_id: u32) -> bool {
    process_session(process_id).is_some_and(|target| target == current_session())
}

#[cfg(target_os = "windows")]
fn process_session(process_id: u32) -> Option<u32> {
    let mut session_id = 0;
    let result = unsafe {
        windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(process_id, &mut session_id)
    };
    (result != 0).then_some(session_id)
}

#[cfg(target_os = "windows")]
fn current_session() -> u32 {
    process_session(std::process::id()).unwrap_or(u32::MAX)
}

#[cfg(target_os = "windows")]
fn process_integrity_relation(process_id: u32) -> IntegrityRelation {
    if process_id == 0 {
        return IntegrityRelation::TargetHigher;
    }
    let Some(target) = process_integrity(process_id) else {
        return IntegrityRelation::TargetHigher;
    };
    let Some(current) = process_integrity(std::process::id()) else {
        return IntegrityRelation::TargetHigher;
    };
    match target.cmp(&current) {
        std::cmp::Ordering::Greater => IntegrityRelation::TargetHigher,
        std::cmp::Ordering::Less => IntegrityRelation::TargetLower,
        std::cmp::Ordering::Equal => IntegrityRelation::Equal,
    }
}

#[cfg(target_os = "windows")]
struct OwnedHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(target_os = "windows")]
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(target_os = "windows")]
fn process_integrity(process_id: u32) -> Option<u32> {
    use std::mem::size_of;
    use std::ptr;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
        TOKEN_QUERY, TokenIntegrityLevel,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return None;
    }
    let process = OwnedHandle(process);
    let mut token: HANDLE = ptr::null_mut();
    let opened = unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) };
    if opened == 0 {
        return None;
    }
    let token = OwnedHandle(token);
    let mut needed = 0u32;
    unsafe {
        GetTokenInformation(
            token.0,
            TokenIntegrityLevel,
            ptr::null_mut(),
            0,
            &mut needed,
        );
    }
    if needed < size_of::<TOKEN_MANDATORY_LABEL>() as u32 {
        return None;
    }
    let word_size = size_of::<usize>();
    let mut bytes = vec![0usize; (needed as usize).div_ceil(word_size)];
    let result = unsafe {
        GetTokenInformation(
            token.0,
            TokenIntegrityLevel,
            bytes.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    };
    if result == 0 {
        return None;
    }
    let label = bytes.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
    let sid = unsafe { (*label).Label.Sid };
    if sid.is_null() {
        return None;
    }
    let count = unsafe { *GetSidSubAuthorityCount(sid) };
    if count == 0 {
        return None;
    }
    let value = unsafe { *GetSidSubAuthority(sid, u32::from(count - 1)) };
    Some(value)
}

#[cfg(target_os = "windows")]
fn win32_error(operation: &str) -> NativeError {
    NativeError(format!(
        "failed to {operation}: {}",
        std::io::Error::last_os_error()
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crate::application::{ApplicationService, Response, TriggerOutcome};
    use crate::effects::autostart::{Autostart, AutostartError};
    use crate::system::{Eligibility, IntegrityRelation, SkipReason, WindowShell, WorkAreaSource};

    use super::*;

    fn normal_facts() -> NativeWindowFacts {
        NativeWindowFacts::APPLICATION
    }

    #[test]
    fn ordinary_foreground_window_is_an_eligible_application() {
        assert_eq!(classify_application(&normal_facts()), Eligibility::Eligible);

        let self_window = NativeWindowFacts {
            current_process: true,
            ..normal_facts()
        };
        assert_eq!(
            classify_application(&self_window),
            Eligibility::Ineligible(SkipReason::SelfWindow)
        );
    }

    #[test]
    fn minimized_window_reports_its_distinct_skip_reason() {
        let minimized = NativeWindowFacts {
            minimized: true,
            ..normal_facts()
        };

        assert_eq!(
            classify_application(&minimized),
            Eligibility::Ineligible(SkipReason::Minimized)
        );
    }

    #[test]
    fn windows_eligibility_matrix_distinguishes_every_skip_state() {
        struct Case {
            name: &'static str,
            facts: NativeWindowFacts,
            expected: Eligibility,
        }

        let cases = [
            Case {
                name: "classic application",
                facts: normal_facts(),
                expected: Eligibility::Eligible,
            },
            Case {
                name: "Explorer file window",
                facts: NativeWindowFacts {
                    shell: WindowShell::ExplorerFile,
                    ..normal_facts()
                },
                expected: Eligibility::Eligible,
            },
            Case {
                name: "UWP or WinUI application frame",
                facts: NativeWindowFacts {
                    shell: WindowShell::UwpWinUi,
                    ..normal_facts()
                },
                expected: Eligibility::Eligible,
            },
            Case {
                name: "self window",
                facts: NativeWindowFacts {
                    current_process: true,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::SelfWindow),
            },
            Case {
                name: "hidden window",
                facts: NativeWindowFacts {
                    visible: false,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::Hidden),
            },
            Case {
                name: "DWM-cloaked window",
                facts: NativeWindowFacts {
                    cloaked: true,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::Cloaked),
            },
            Case {
                name: "non-top-level window",
                facts: NativeWindowFacts {
                    top_level: false,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::NonNormalType),
            },
            Case {
                name: "zero-sized window",
                facts: NativeWindowFacts {
                    nonzero_size: false,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::EmptyGeometry),
            },
            Case {
                name: "minimized window",
                facts: NativeWindowFacts {
                    minimized: true,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::Minimized),
            },
            Case {
                name: "maximized window",
                facts: NativeWindowFacts {
                    maximized: true,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::Maximized),
            },
            Case {
                name: "fullscreen window",
                facts: NativeWindowFacts {
                    outer_frame: Some(Rect {
                        x: 0,
                        y: 0,
                        width: 1_920,
                        height: 1_080,
                    }),
                    monitor: Some(Rect {
                        x: 0,
                        y: 0,
                        width: 1_920,
                        height: 1_080,
                    }),
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::Fullscreen),
            },
            Case {
                name: "owner window",
                facts: NativeWindowFacts {
                    owned: true,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::Owned),
            },
            Case {
                name: "dialog",
                facts: NativeWindowFacts {
                    dialog: true,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::Dialog),
            },
            Case {
                name: "tool window",
                facts: NativeWindowFacts {
                    tool_window: true,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::Utility),
            },
            Case {
                name: "no-activate window",
                facts: NativeWindowFacts {
                    no_activate: true,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::NoActivate),
            },
            Case {
                name: "Windows Shell surface",
                facts: NativeWindowFacts {
                    shell: WindowShell::SystemUi,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::ShellSurface),
            },
            Case {
                name: "different-session window",
                facts: NativeWindowFacts {
                    same_session: false,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::DifferentSession),
            },
            Case {
                name: "higher-integrity window",
                facts: NativeWindowFacts {
                    integrity: IntegrityRelation::TargetHigher,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::PermissionRestricted),
            },
            Case {
                name: "integrity cannot be queried",
                facts: NativeWindowFacts {
                    integrity: IntegrityRelation::Unknown,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::PermissionRestricted),
            },
            Case {
                name: "lower-integrity window",
                facts: NativeWindowFacts {
                    integrity: IntegrityRelation::TargetLower,
                    ..normal_facts()
                },
                expected: Eligibility::Eligible,
            },
        ];

        for case in cases {
            assert_eq!(
                classify_application(&case.facts),
                case.expected,
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn window_facts_preserve_explorer_and_winui_while_skipping_shell_surfaces() {
        struct Case {
            name: &'static str,
            facts: NativeWindowFacts,
            expected: Eligibility,
        }

        let cases = [
            Case {
                name: "Explorer file window",
                facts: NativeWindowFacts {
                    shell: WindowShell::ExplorerFile,
                    ..normal_facts()
                },
                expected: Eligibility::Eligible,
            },
            Case {
                name: "WinUI application frame",
                facts: NativeWindowFacts {
                    shell: WindowShell::UwpWinUi,
                    ..normal_facts()
                },
                expected: Eligibility::Eligible,
            },
            Case {
                name: "shell Start or Search surface",
                facts: NativeWindowFacts {
                    shell: WindowShell::SystemUi,
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::ShellSurface),
            },
        ];

        for case in cases {
            let mut native = fake_native(
                Rect {
                    x: 100,
                    y: 100,
                    width: 500,
                    height: 300,
                },
                Rect {
                    x: 0,
                    y: 0,
                    width: 1_000,
                    height: 800,
                },
            );
            native.foreground.as_mut().expect("foreground").state = case.facts;
            if matches!(case.expected, Eligibility::Ineligible(_)) {
                native.frame_error = Some("shell facts must stop before DWM geometry");
            }

            let snapshot = WindowsWindowSystem::new(native)
                .snapshot_current_window()
                .expect("snapshot succeeds")
                .expect("foreground exists");
            assert_eq!(snapshot.eligibility, case.expected, "{}", case.name);
        }
    }

    #[test]
    fn frameless_normal_window_remains_eligible_through_the_window_system_snapshot() {
        let snapshot = WindowsWindowSystem::new(fake_native(
            Rect {
                x: 100,
                y: 100,
                width: 500,
                height: 300,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1_000,
                height: 800,
            },
        ))
        .snapshot_current_window()
        .expect("snapshot succeeds")
        .expect("foreground exists");

        assert_eq!(snapshot.eligibility, Eligibility::Eligible);
    }

    #[test]
    fn public_window_snapshot_classifies_frameless_fullscreen_and_oversized_facts() {
        struct Case {
            name: &'static str,
            facts: NativeWindowFacts,
            expected: Eligibility,
        }

        let cases = [
            Case {
                name: "frameless normal application",
                facts: NativeWindowFacts {
                    frameless: true,
                    ..normal_facts()
                },
                expected: Eligibility::Eligible,
            },
            Case {
                name: "display-covering frameless window with an auto-hidden taskbar",
                facts: NativeWindowFacts {
                    frameless: true,
                    outer_frame: Some(Rect {
                        x: -1_921,
                        y: -1,
                        width: 1_920,
                        height: 1_080,
                    }),
                    monitor: Some(Rect {
                        x: -1_920,
                        y: 0,
                        width: 1_920,
                        height: 1_080,
                    }),
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::Fullscreen),
            },
            Case {
                name: "fullscreen-sized frameless window with a visible taskbar reservation",
                facts: NativeWindowFacts {
                    frameless: true,
                    outer_frame: Some(Rect {
                        x: 0,
                        y: 0,
                        width: 1_920,
                        height: 1_080,
                    }),
                    monitor: Some(Rect {
                        x: 0,
                        y: 0,
                        width: 1_920,
                        height: 1_080,
                    }),
                    ..normal_facts()
                },
                expected: Eligibility::Ineligible(SkipReason::Fullscreen),
            },
            Case {
                name: "oversized or spanning window that does not match a display exactly",
                facts: NativeWindowFacts {
                    frameless: true,
                    outer_frame: Some(Rect {
                        x: -1_940,
                        y: -20,
                        width: 1_920,
                        height: 1_080,
                    }),
                    monitor: Some(Rect {
                        x: -1_920,
                        y: 0,
                        width: 1_920,
                        height: 1_080,
                    }),
                    ..normal_facts()
                },
                expected: Eligibility::Eligible,
            },
        ];

        for case in cases {
            let mut native = fake_native(
                Rect {
                    x: -1_920,
                    y: 0,
                    width: 1_920,
                    height: 1_080,
                },
                Rect {
                    x: -1_920,
                    y: 0,
                    width: 1_920,
                    height: 1_080,
                },
            );
            native.foreground.as_mut().expect("foreground").state = case.facts;
            if matches!(case.expected, Eligibility::Ineligible(_)) {
                native.frame_error = Some("fullscreen facts stop before DWM placement geometry");
            }

            let snapshot = WindowsWindowSystem::new(native)
                .snapshot_current_window()
                .expect("snapshot succeeds")
                .expect("foreground exists");
            assert_eq!(snapshot.eligibility, case.expected, "{}", case.name);
        }
    }

    #[test]
    fn work_area_candidates_keep_native_display_identity_and_primary_mapping() {
        let mut native = fake_native(
            Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1_000,
                height: 800,
            },
        );
        native.work_areas = vec![
            NativeWorkArea {
                display_id: 0x9001,
                rect: Rect {
                    x: 1_000,
                    y: 0,
                    width: 800,
                    height: 800,
                },
                primary: false,
            },
            NativeWorkArea {
                display_id: 0x1001,
                rect: Rect {
                    x: 0,
                    y: 0,
                    width: 1_000,
                    height: 800,
                },
                primary: true,
            },
        ];

        let snapshot = WindowsWindowSystem::new(native)
            .work_areas()
            .expect("Work areas are available");

        assert_eq!(
            snapshot
                .candidates
                .iter()
                .map(|candidate| candidate.index)
                .collect::<Vec<_>>(),
            [0x9001, 0x1001]
        );
        assert_eq!(snapshot.primary_index, Some(0x1001));

        let tied_outer = Rect {
            x: 900,
            y: 100,
            width: 200,
            height: 200,
        };
        let selected =
            crate::application::select_work_area(&snapshot, tied_outer).expect("tie is selectable");
        assert_eq!(selected.candidate.index, 0x1001);
        assert_eq!(
            selected.fallback,
            Some(crate::application::WorkAreaSelectionFallback::Tie)
        );
    }

    #[test]
    fn snap_like_application_window_has_no_special_eligibility_rejection() {
        let mut native = fake_native(
            Rect {
                x: 0,
                y: 0,
                width: 960,
                height: 1_080,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1_920,
                height: 1_040,
            },
        );
        native.foreground.as_mut().expect("foreground").state = NativeWindowFacts {
            frameless: false,
            outer_frame: Some(Rect {
                x: 0,
                y: 0,
                width: 960,
                height: 1_080,
            }),
            monitor: Some(Rect {
                x: 0,
                y: 0,
                width: 1_920,
                height: 1_080,
            }),
            ..normal_facts()
        };

        let snapshot = WindowsWindowSystem::new(native)
            .snapshot_current_window()
            .expect("snapshot succeeds")
            .expect("foreground exists");
        assert_eq!(snapshot.eligibility, Eligibility::Eligible);
    }

    #[test]
    fn pointer_sized_windows_get_stable_u32_diagnostic_ids() {
        let mut handles = WindowHandleMap::default();
        let large = usize::MAX;
        let id = handles.get(large);
        assert_ne!(id, 0);
        assert_eq!(handles.get(large), id);
        assert_ne!(handles.get(7), id);
    }

    #[test]
    fn ineligible_window_does_not_touch_dwm_geometry() {
        let mut native = fake_native(
            Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1_000,
                height: 800,
            },
        );
        native
            .foreground
            .as_mut()
            .expect("foreground")
            .state
            .maximized = true;
        native.frame_error = Some("DWM must not be queried for a skipped window");
        let service = ApplicationService::new(WindowsWindowSystem::new(native), DisabledAutostart);

        assert!(matches!(
            service.trigger().expect("ineligible Trigger is skipped"),
            Response::Skipped(crate::application::TriggerSkip::IneligibleWindow {
                reason: SkipReason::Maximized,
                ..
            })
        ));
    }

    #[test]
    fn every_ineligible_window_is_skipped_before_work_area_or_placement_lookups() {
        type Mutation = fn(&mut NativeWindowFacts);
        let reasons: [(SkipReason, Mutation); 15] = [
            (SkipReason::Hidden, |facts| facts.visible = false),
            (SkipReason::Cloaked, |facts| facts.cloaked = true),
            (SkipReason::NonNormalType, |facts| facts.top_level = false),
            (SkipReason::EmptyGeometry, |facts| {
                facts.nonzero_size = false
            }),
            (SkipReason::Minimized, |facts| facts.minimized = true),
            (SkipReason::Maximized, |facts| facts.maximized = true),
            (SkipReason::Fullscreen, |facts| {
                facts.outer_frame = Some(Rect {
                    x: 0,
                    y: 0,
                    width: 1_920,
                    height: 1_080,
                });
                facts.monitor = facts.outer_frame;
            }),
            (SkipReason::Owned, |facts| facts.owned = true),
            (SkipReason::Dialog, |facts| facts.dialog = true),
            (SkipReason::Utility, |facts| facts.tool_window = true),
            (SkipReason::NoActivate, |facts| facts.no_activate = true),
            (SkipReason::ShellSurface, |facts| {
                facts.shell = WindowShell::SystemUi
            }),
            (SkipReason::SelfWindow, |facts| facts.current_process = true),
            (SkipReason::DifferentSession, |facts| {
                facts.same_session = false
            }),
            (SkipReason::PermissionRestricted, |facts| {
                facts.integrity = IntegrityRelation::TargetHigher
            }),
        ];

        for (reason, make_ineligible) in reasons {
            let mut native = fake_native(
                Rect {
                    x: 0,
                    y: 0,
                    width: 100,
                    height: 100,
                },
                Rect {
                    x: 0,
                    y: 0,
                    width: 1_000,
                    height: 800,
                },
            );
            make_ineligible(&mut native.foreground.as_mut().expect("foreground").state);
            native.frame_error = Some("DWM must not be queried for an ineligible window");
            native.window_rect_error =
                Some("the Win32 rectangle must not be queried for an ineligible window");
            native.work_area_error =
                Some("Work areas must not be queried for an ineligible window");
            native.placement_error =
                Some("an ineligible window must not receive a placement request");
            let placements = Arc::clone(&native.placements);
            let service =
                ApplicationService::new(WindowsWindowSystem::new(native), DisabledAutostart);

            assert_eq!(
                service.trigger().expect("ineligible Trigger is a skip"),
                Response::Skipped(crate::application::TriggerSkip::IneligibleWindow {
                    window: 42,
                    reason,
                }),
                "{reason:?}"
            );
            assert!(placements.lock().expect("placement mutex").is_empty());
        }
    }

    struct DisabledAutostart;

    impl Autostart for DisabledAutostart {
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

    struct FakeNative {
        foreground: Option<NativeForegroundWindow>,
        outer: Rect,
        window_rect_value: Rect,
        work_areas: Vec<NativeWorkArea>,
        frame_error: Option<&'static str>,
        window_rect_error: Option<&'static str>,
        work_area_error: Option<&'static str>,
        placement_error: Option<&'static str>,
        placements: Arc<Mutex<Vec<(NativeWindowHandle, NativeWindowPosition)>>>,
    }

    impl WindowsNative for FakeNative {
        fn foreground_window(&self) -> Result<Option<NativeForegroundWindow>, NativeError> {
            Ok(self.foreground)
        }

        fn extended_frame_bounds(&self, _window: NativeWindowHandle) -> Result<Rect, NativeError> {
            match self.frame_error {
                Some(error) => Err(NativeError(error.into())),
                None => Ok(self.outer),
            }
        }

        fn window_rect(&self, _window: NativeWindowHandle) -> Result<Rect, NativeError> {
            match self.window_rect_error {
                Some(error) => Err(NativeError(error.into())),
                None => Ok(self.window_rect_value),
            }
        }

        fn work_areas(&self) -> Result<Vec<NativeWorkArea>, NativeError> {
            match self.work_area_error {
                Some(error) => Err(NativeError(error.into())),
                None => Ok(self.work_areas.clone()),
            }
        }

        fn place_window(
            &self,
            window: NativeWindowHandle,
            target: NativeWindowPosition,
        ) -> Result<(), NativeError> {
            if let Some(error) = self.placement_error {
                return Err(NativeError(error.into()));
            }
            self.placements
                .lock()
                .expect("fake placement mutex poisoned")
                .push((window, target));
            Ok(())
        }
    }

    fn fake_native(outer: Rect, work_area: Rect) -> FakeNative {
        FakeNative {
            foreground: Some(NativeForegroundWindow {
                handle: 42,
                identity: NativeWindowHandle(42),
                state: normal_facts(),
            }),
            outer,
            window_rect_value: outer,
            work_areas: vec![NativeWorkArea {
                display_id: 0x1001,
                rect: work_area,
                primary: true,
            }],
            frame_error: None,
            window_rect_error: None,
            work_area_error: None,
            placement_error: None,
            placements: Arc::new(Mutex::new(Vec::new())),
        }
    }

    #[test]
    fn one_win32_trigger_centers_the_dwm_outer_frame_in_physical_pixels() {
        let native = fake_native(
            Rect {
                x: 10,
                y: 20,
                width: 500,
                height: 300,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1000,
                height: 800,
            },
        );
        let native_placements = Arc::clone(&native.placements);
        let service = ApplicationService::new(WindowsWindowSystem::new(native), DisabledAutostart);

        let response = service.trigger().expect("Windows Trigger succeeds");

        assert_eq!(
            response,
            Response::Centered(Some(TriggerOutcome {
                window: 42,
                original: Rect {
                    x: 10,
                    y: 20,
                    width: 500,
                    height: 300,
                },
                target: Rect {
                    x: 250,
                    y: 250,
                    width: 500,
                    height: 300,
                },
                work_area: crate::application::WorkAreaSelection {
                    candidate: WorkAreaCandidate {
                        index: 0x1001,
                        rect: Rect {
                            x: 0,
                            y: 0,
                            width: 1000,
                            height: 800,
                        },
                    },
                    fallback: None,
                },
                work_area_source: WorkAreaSource::WindowsMonitor,
                work_area_source_fallback: None,
            }))
        );
        assert_eq!(
            native_placements
                .lock()
                .expect("fake placement mutex poisoned")
                .as_slice(),
            &[(
                NativeWindowHandle(42),
                NativeWindowPosition { x: 250, y: 250 }
            )]
        );
    }

    #[test]
    fn multi_display_trigger_uses_greatest_intersection_and_stable_primary_ties() {
        struct Case {
            name: &'static str,
            outer: Rect,
            work_areas: Vec<NativeWorkArea>,
            expected_candidate: WorkAreaCandidate,
            expected_target: Rect,
            expected_fallback: Option<crate::application::WorkAreaSelectionFallback>,
        }

        let left_work = NativeWorkArea {
            display_id: 0x9001,
            rect: Rect {
                x: -1_920,
                y: -240,
                width: 1_920,
                height: 1_080,
            },
            primary: false,
        };
        let primary_work = NativeWorkArea {
            display_id: 0x1001,
            rect: Rect {
                x: 0,
                y: 0,
                width: 2_560,
                height: 1_400,
            },
            primary: true,
        };
        let cases = [
            Case {
                name: "largest intersection wins over vector order",
                outer: Rect {
                    x: -300,
                    y: 100,
                    width: 900,
                    height: 600,
                },
                work_areas: vec![primary_work, left_work],
                expected_candidate: WorkAreaCandidate {
                    index: 0x1001,
                    rect: primary_work.rect,
                },
                expected_target: Rect {
                    x: 830,
                    y: 400,
                    width: 900,
                    height: 600,
                },
                expected_fallback: None,
            },
            Case {
                name: "equal intersections prefer the primary monitor",
                outer: Rect {
                    x: -100,
                    y: 100,
                    width: 200,
                    height: 200,
                },
                work_areas: vec![left_work, primary_work],
                expected_candidate: WorkAreaCandidate {
                    index: 0x1001,
                    rect: primary_work.rect,
                },
                expected_target: Rect {
                    x: 1_180,
                    y: 600,
                    width: 200,
                    height: 200,
                },
                expected_fallback: Some(crate::application::WorkAreaSelectionFallback::Tie),
            },
            Case {
                name: "zero intersection falls back to the primary monitor",
                outer: Rect {
                    x: 4_000,
                    y: 4_000,
                    width: 200,
                    height: 200,
                },
                work_areas: vec![left_work, primary_work],
                expected_candidate: WorkAreaCandidate {
                    index: 0x1001,
                    rect: primary_work.rect,
                },
                expected_target: Rect {
                    x: 1_180,
                    y: 600,
                    width: 200,
                    height: 200,
                },
                expected_fallback: Some(
                    crate::application::WorkAreaSelectionFallback::ZeroIntersection,
                ),
            },
            Case {
                name: "equal intersections without primary use the stable lowest index",
                outer: Rect {
                    x: -100,
                    y: 100,
                    width: 200,
                    height: 200,
                },
                work_areas: vec![
                    NativeWorkArea {
                        display_id: 0x9001,
                        rect: left_work.rect,
                        primary: false,
                    },
                    NativeWorkArea {
                        display_id: 0x1001,
                        rect: primary_work.rect,
                        primary: false,
                    },
                ],
                expected_candidate: WorkAreaCandidate {
                    index: 0x1001,
                    rect: primary_work.rect,
                },
                expected_target: Rect {
                    x: 1_180,
                    y: 600,
                    width: 200,
                    height: 200,
                },
                expected_fallback: Some(crate::application::WorkAreaSelectionFallback::Tie),
            },
        ];

        for case in cases {
            let mut native = fake_native(case.outer, case.work_areas[0].rect);
            native.work_areas = case.work_areas;
            let service =
                ApplicationService::new(WindowsWindowSystem::new(native), DisabledAutostart);

            assert_eq!(
                service.trigger().expect("multi-display Trigger succeeds"),
                Response::Centered(Some(TriggerOutcome {
                    window: 42,
                    original: case.outer,
                    target: case.expected_target,
                    work_area: crate::application::WorkAreaSelection {
                        candidate: case.expected_candidate,
                        fallback: case.expected_fallback,
                    },
                    work_area_source: WorkAreaSource::WindowsMonitor,
                    work_area_source_fallback: None,
                })),
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn mixed_dpi_taskbar_and_oversized_work_areas_use_reported_physical_rectangles() {
        struct Case {
            name: &'static str,
            outer: Rect,
            work_area: Rect,
            expected_target: Rect,
        }

        let cases = [
            Case {
                name: "200 percent display left of primary with a forty-eight pixel work-area inset",
                outer: Rect {
                    x: -2_900,
                    y: -360,
                    width: 1_000,
                    height: 700,
                },
                work_area: Rect {
                    x: -3_840,
                    y: -480,
                    width: 3_840,
                    height: 2_112,
                },
                expected_target: Rect {
                    x: -2_420,
                    y: 226,
                    width: 1_000,
                    height: 700,
                },
            },
            Case {
                name: "non-primary taskbar on the left is excluded by GetMonitorInfoW",
                outer: Rect {
                    x: -1_000,
                    y: 200,
                    width: 700,
                    height: 500,
                },
                work_area: Rect {
                    x: -1_920,
                    y: 0,
                    width: 1_824,
                    height: 1_080,
                },
                expected_target: Rect {
                    x: -1_358,
                    y: 290,
                    width: 700,
                    height: 500,
                },
            },
            Case {
                name: "auto-hide taskbar reports an empty reservation",
                outer: Rect {
                    x: 200,
                    y: 200,
                    width: 800,
                    height: 600,
                },
                work_area: Rect {
                    x: 0,
                    y: 0,
                    width: 1_920,
                    height: 1_080,
                },
                expected_target: Rect {
                    x: 560,
                    y: 240,
                    width: 800,
                    height: 600,
                },
            },
            Case {
                name: "oversized odd window splits negative overflow evenly",
                outer: Rect {
                    x: 100,
                    y: 100,
                    width: 2_001,
                    height: 1_301,
                },
                work_area: Rect {
                    x: 0,
                    y: 0,
                    width: 2_000,
                    height: 1_300,
                },
                expected_target: Rect {
                    x: -1,
                    y: -1,
                    width: 2_001,
                    height: 1_301,
                },
            },
        ];

        for case in cases {
            let service = ApplicationService::new(
                WindowsWindowSystem::new(fake_native(case.outer, case.work_area)),
                DisabledAutostart,
            );

            assert_eq!(
                service
                    .trigger()
                    .expect("physical-coordinate Trigger succeeds"),
                Response::Centered(Some(TriggerOutcome {
                    window: 42,
                    original: case.outer,
                    target: case.expected_target,
                    work_area: crate::application::WorkAreaSelection {
                        candidate: WorkAreaCandidate {
                            index: 0x1001,
                            rect: case.work_area,
                        },
                        fallback: None,
                    },
                    work_area_source: WorkAreaSource::WindowsMonitor,
                    work_area_source_fallback: None,
                })),
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn invisible_resize_borders_are_subtracted_before_set_window_pos() {
        let window_rect = Rect {
            x: 92,
            y: 61,
            width: 516,
            height: 339,
        };
        let target = windows_window_rect_target(
            MoveTarget {
                outer_x: 250,
                outer_y: 250,
                client_width: 500,
                client_height: 300,
                frame_extents: FrameExtents::default(),
            },
            Point { x: 100, y: 100 },
            Point {
                x: window_rect.x,
                y: window_rect.y,
            },
        )
        .expect("valid DWM and Win32 window rectangles");

        assert_eq!((target.x, target.y), (242, 211));
        let visible_after_placement = Rect {
            x: target.x + (100 - 92),
            y: target.y + (100 - 61),
            width: window_rect.width - 16,
            height: window_rect.height - 39,
        };
        assert!(visible_after_placement.center().x.abs_diff(500) <= 2);
        assert!(visible_after_placement.center().y.abs_diff(400) <= 2);
    }

    #[test]
    fn translated_window_rects_keep_the_visible_frame_within_two_pixels_of_work_area_center() {
        struct Case {
            name: &'static str,
            outer: Rect,
            target: Rect,
            window_rect: Rect,
            work_area: Rect,
            expected_window_position: NativeWindowPosition,
        }

        let cases = [
            Case {
                name: "positive invisible borders",
                outer: Rect {
                    x: 100,
                    y: 100,
                    width: 500,
                    height: 300,
                },
                target: Rect {
                    x: 250,
                    y: 250,
                    width: 500,
                    height: 300,
                },
                window_rect: Rect {
                    x: 92,
                    y: 61,
                    width: 516,
                    height: 339,
                },
                work_area: Rect {
                    x: 0,
                    y: 0,
                    width: 1_000,
                    height: 800,
                },
                expected_window_position: NativeWindowPosition { x: 242, y: 211 },
            },
            Case {
                name: "negative screen coordinates",
                outer: Rect {
                    x: -1_700,
                    y: -300,
                    width: 500,
                    height: 300,
                },
                target: Rect {
                    x: -1_650,
                    y: -650,
                    width: 500,
                    height: 300,
                },
                window_rect: Rect {
                    x: -1_708,
                    y: -339,
                    width: 516,
                    height: 339,
                },
                work_area: Rect {
                    x: -2_200,
                    y: -1_000,
                    width: 1_600,
                    height: 1_000,
                },
                expected_window_position: NativeWindowPosition { x: -1_658, y: -689 },
            },
            Case {
                name: "negative origin offset",
                outer: Rect {
                    x: 100,
                    y: 100,
                    width: 500,
                    height: 300,
                },
                target: Rect {
                    x: 250,
                    y: 250,
                    width: 500,
                    height: 300,
                },
                window_rect: Rect {
                    x: 120,
                    y: 140,
                    width: 500,
                    height: 300,
                },
                work_area: Rect {
                    x: 0,
                    y: 0,
                    width: 1_000,
                    height: 800,
                },
                expected_window_position: NativeWindowPosition { x: 270, y: 290 },
            },
            Case {
                name: "zero origin offset",
                outer: Rect {
                    x: -300,
                    y: 40,
                    width: 500,
                    height: 300,
                },
                target: Rect {
                    x: -1_050,
                    y: -50,
                    width: 500,
                    height: 300,
                },
                window_rect: Rect {
                    x: -300,
                    y: 40,
                    width: 500,
                    height: 300,
                },
                work_area: Rect {
                    x: -1_600,
                    y: -400,
                    width: 1_600,
                    height: 1_000,
                },
                expected_window_position: NativeWindowPosition { x: -1_050, y: -50 },
            },
            Case {
                name: "oversized odd-sized window",
                outer: Rect {
                    x: 100,
                    y: 100,
                    width: 1_201,
                    height: 901,
                },
                target: Rect {
                    x: -101,
                    y: -51,
                    width: 1_201,
                    height: 901,
                },
                window_rect: Rect {
                    x: 95,
                    y: 99,
                    width: 1_217,
                    height: 940,
                },
                work_area: Rect {
                    x: 0,
                    y: 0,
                    width: 1_000,
                    height: 800,
                },
                expected_window_position: NativeWindowPosition { x: -106, y: -52 },
            },
            Case {
                name: "mixed-scale monitor with wider scaled border",
                outer: Rect {
                    x: -3_210,
                    y: 120,
                    width: 640,
                    height: 480,
                },
                target: Rect {
                    x: -3_200,
                    y: 60,
                    width: 640,
                    height: 480,
                },
                window_rect: Rect {
                    x: -3_222,
                    y: 81,
                    width: 668,
                    height: 543,
                },
                work_area: Rect {
                    x: -3_840,
                    y: -240,
                    width: 1_920,
                    height: 1_080,
                },
                expected_window_position: NativeWindowPosition { x: -3_212, y: 21 },
            },
        ];

        for case in cases {
            let position = windows_window_rect_target(
                MoveTarget {
                    outer_x: case.target.x,
                    outer_y: case.target.y,
                    client_width: case.target.width,
                    client_height: case.target.height,
                    frame_extents: FrameExtents::default(),
                },
                Point {
                    x: case.outer.x,
                    y: case.outer.y,
                },
                Point {
                    x: case.window_rect.x,
                    y: case.window_rect.y,
                },
            )
            .unwrap_or_else(|error| panic!("{}: {}", case.name, error.0));
            assert_eq!(
                position, case.expected_window_position,
                "{}: SetWindowPos origin",
                case.name
            );

            let visible_outer = Rect {
                x: position.x + (case.outer.x - case.window_rect.x),
                y: position.y + (case.outer.y - case.window_rect.y),
                width: case.outer.width,
                height: case.outer.height,
            };
            let visible_center = visible_outer.center();
            let work_area_center = case.work_area.center();
            assert!(
                visible_center.x.abs_diff(work_area_center.x) <= 2,
                "{}: visible center x {:?} is more than 2 px from Work area center {:?}",
                case.name,
                visible_center,
                work_area_center
            );
            assert!(
                visible_center.y.abs_diff(work_area_center.y) <= 2,
                "{}: visible center y {:?} is more than 2 px from Work area center {:?}",
                case.name,
                visible_center,
                work_area_center
            );
        }
    }

    #[test]
    fn window_rect_translation_rejects_coordinates_outside_set_window_pos_range() {
        let error = windows_window_rect_target(
            MoveTarget {
                outer_x: 0,
                outer_y: 0,
                client_width: 1,
                client_height: 1,
                frame_extents: FrameExtents::default(),
            },
            Point { x: i32::MAX, y: 0 },
            Point { x: i32::MIN, y: 0 },
        )
        .expect_err("an i64 offset outside i32 must not reach SetWindowPos");

        assert_eq!(
            error.0,
            "SetWindowPos target x is outside the supported range"
        );
    }

    #[test]
    fn trigger_translates_visible_outer_target_into_window_rect_position() {
        let mut native = fake_native(
            Rect {
                x: 100,
                y: 100,
                width: 500,
                height: 300,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1_000,
                height: 800,
            },
        );
        native.window_rect_value = Rect {
            x: 92,
            y: 61,
            width: 516,
            height: 339,
        };
        let placements = Arc::clone(&native.placements);
        let service = ApplicationService::new(WindowsWindowSystem::new(native), DisabledAutostart);

        service.trigger().expect("Windows Trigger succeeds");

        assert_eq!(
            *placements
                .lock()
                .expect("fake placement mutex poisoned")
                .first()
                .expect("placement submitted"),
            (
                NativeWindowHandle(42),
                NativeWindowPosition { x: 242, y: 211 }
            )
        );
    }

    #[test]
    fn offset_borders_center_the_dwm_frame_in_a_negative_work_area() {
        let mut native = fake_native(
            Rect {
                x: -1_700,
                y: -300,
                width: 500,
                height: 300,
            },
            Rect {
                x: -2_200,
                y: -1_000,
                width: 1_600,
                height: 1_000,
            },
        );
        native.window_rect_value = Rect {
            x: -1_708,
            y: -339,
            width: 516,
            height: 339,
        };
        let placements = Arc::clone(&native.placements);
        let service = ApplicationService::new(WindowsWindowSystem::new(native), DisabledAutostart);

        assert!(matches!(
            service
                .trigger()
                .expect("negative-coordinate Trigger succeeds"),
            Response::Centered(Some(TriggerOutcome {
                target: Rect {
                    x: -1_650,
                    y: -650,
                    width: 500,
                    height: 300,
                },
                ..
            }))
        ));
        let (_, position) = *placements
            .lock()
            .expect("placement mutex")
            .first()
            .expect("placement submitted");
        assert_eq!(position, NativeWindowPosition { x: -1_658, y: -689 });

        let visible_after_placement = Rect {
            x: position.x + (-1_700 - -1_708),
            y: position.y + (-300 - -339),
            width: 500,
            height: 300,
        };
        assert_eq!(
            visible_after_placement,
            Rect {
                x: -1_650,
                y: -650,
                width: 500,
                height: 300,
            }
        );
        let center = visible_after_placement.center();
        let work_area_center = Point { x: -1_400, y: -500 };
        assert!(center.x.abs_diff(work_area_center.x) <= 2);
        assert!(center.y.abs_diff(work_area_center.y) <= 2);
    }

    #[test]
    fn positive_and_negative_display_coordinates_use_the_same_floor_policy() {
        let native = fake_native(
            Rect {
                x: -1_600,
                y: -200,
                width: 800,
                height: 600,
            },
            Rect {
                x: -1_600,
                y: -200,
                width: 1_601,
                height: 1_001,
            },
        );
        let service = ApplicationService::new(WindowsWindowSystem::new(native), DisabledAutostart);

        assert!(matches!(
            service
                .trigger()
                .expect("negative-coordinate Trigger succeeds"),
            Response::Centered(Some(TriggerOutcome {
                target: Rect {
                    x: -1_200,
                    y: 0,
                    width: 800,
                    height: 600,
                },
                ..
            }))
        ));
    }

    #[test]
    fn oversized_window_keeps_its_size_and_splits_overflow_evenly() {
        let native = fake_native(
            Rect {
                x: 100,
                y: 100,
                width: 1_201,
                height: 901,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1_000,
                height: 800,
            },
        );
        let service = ApplicationService::new(WindowsWindowSystem::new(native), DisabledAutostart);

        assert_eq!(
            service.trigger().expect("oversized Trigger succeeds"),
            Response::Centered(Some(TriggerOutcome {
                window: 42,
                original: Rect {
                    x: 100,
                    y: 100,
                    width: 1_201,
                    height: 901,
                },
                target: Rect {
                    x: -101,
                    y: -51,
                    width: 1_201,
                    height: 901,
                },
                work_area: crate::application::WorkAreaSelection {
                    candidate: WorkAreaCandidate {
                        index: 0x1001,
                        rect: Rect {
                            x: 0,
                            y: 0,
                            width: 1_000,
                            height: 800,
                        },
                    },
                    fallback: None,
                },
                work_area_source: WorkAreaSource::WindowsMonitor,
                work_area_source_fallback: None,
            }))
        );
    }

    #[test]
    fn native_fact_errors_are_visible_and_do_not_submit_a_placement() {
        let mut frame_failure = fake_native(
            Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1_000,
                height: 800,
            },
        );
        frame_failure.frame_error = Some("DWM extended frame bounds unavailable");
        let frame_placements = Arc::clone(&frame_failure.placements);
        let frame_service =
            ApplicationService::new(WindowsWindowSystem::new(frame_failure), DisabledAutostart);
        assert_eq!(
            frame_service
                .trigger()
                .expect_err("DWM error is returned")
                .to_string(),
            "window system operation failed: DWM extended frame bounds unavailable"
        );
        assert!(frame_placements.lock().expect("placement mutex").is_empty());

        let mut window_rect_failure = fake_native(
            Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1_000,
                height: 800,
            },
        );
        window_rect_failure.window_rect_error = Some("GetWindowRect unavailable");
        let window_rect_service = ApplicationService::new(
            WindowsWindowSystem::new(window_rect_failure),
            DisabledAutostart,
        );
        assert_eq!(
            window_rect_service
                .trigger()
                .expect_err("GetWindowRect error is returned")
                .to_string(),
            "window system operation failed: GetWindowRect unavailable"
        );
        assert!(
            window_rect_service
                .window_system()
                .handles
                .lock()
                .expect("handles mutex")
                .is_empty()
        );

        let mut work_area_failure = fake_native(
            Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1_000,
                height: 800,
            },
        );
        work_area_failure.work_area_error = Some("GetMonitorInfoW unavailable");
        let work_area_placements = Arc::clone(&work_area_failure.placements);
        let work_area_service = ApplicationService::new(
            WindowsWindowSystem::new(work_area_failure),
            DisabledAutostart,
        );
        assert_eq!(
            work_area_service
                .trigger()
                .expect_err("Work area error is returned")
                .to_string(),
            "window system operation failed: GetMonitorInfoW unavailable"
        );
        assert!(
            work_area_placements
                .lock()
                .expect("placement mutex")
                .is_empty()
        );
    }

    #[test]
    fn successful_placement_is_a_submitted_request_and_failure_is_returned() {
        let successful = fake_native(
            Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1_000,
                height: 800,
            },
        );
        let successful_submissions = Arc::clone(&successful.placements);
        let service =
            ApplicationService::new(WindowsWindowSystem::new(successful), DisabledAutostart);
        assert!(matches!(
            service.trigger().expect("submitted placement succeeds"),
            Response::Centered(Some(_))
        ));
        assert_eq!(
            successful_submissions
                .lock()
                .expect("placement mutex")
                .len(),
            1
        );

        let mut rejected = fake_native(
            Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            Rect {
                x: 0,
                y: 0,
                width: 1_000,
                height: 800,
            },
        );
        rejected.placement_error = Some("SetWindowPos rejected the request");
        let service =
            ApplicationService::new(WindowsWindowSystem::new(rejected), DisabledAutostart);
        assert_eq!(
            service
                .trigger()
                .expect_err("rejected placement is returned")
                .to_string(),
            "window system operation failed: SetWindowPos rejected the request"
        );
    }
}
