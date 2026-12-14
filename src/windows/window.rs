//! Native Windows window facts translated into the shared window-system port.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::application::{Point, Rect};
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
            .map(|candidate| candidate.index);
        Ok(WorkAreaSnapshot {
            candidates: candidates
                .into_iter()
                .map(|candidate| WorkAreaCandidate {
                    index: candidate.index,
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
    pub index: usize,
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
            GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_CHILD,
            WS_EX_DLGMODALFRAME, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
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
            let handle = self
                .handles
                .lock()
                .expect("Win32 window-handle map poisoned")
                .get(hwnd as usize);
            Ok(Some(NativeForegroundWindow {
                handle,
                identity: hwnd.into(),
                state: NativeWindowFacts {
                    current_process: process_id == std::process::id(),
                    visible: IsWindowVisible(hwnd) != 0,
                    top_level: top_level && style & WS_CHILD == 0,
                    minimized: IsIconic(hwnd) != 0,
                    maximized: windows_sys::Win32::UI::WindowsAndMessaging::IsZoomed(hwnd) != 0,
                    owned: !owner.is_null(),
                    tool_window: extended_style & WS_EX_TOOLWINDOW != 0,
                    no_activate: extended_style & WS_EX_NOACTIVATE != 0,
                    dialog: extended_style & WS_EX_DLGMODALFRAME != 0
                        || class_name(hwnd).eq_ignore_ascii_case("#32770"),
                },
            }))
        }
    }

    fn extended_frame_bounds(&self, window: NativeWindowHandle) -> Result<Rect, NativeError> {
        use std::mem::size_of;

        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::Graphics::Dwm::{
            DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
        };

        let hwnd = decode_window(window);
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

    fn window_rect(&self, window: NativeWindowHandle) -> Result<Rect, NativeError> {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;

        let mut bounds = RECT::default();
        // SAFETY: bounds points to a RECT and the HWND came from the current
        // foreground-window snapshot.
        let result = unsafe { GetWindowRect(decode_window(window), &mut bounds) };
        if result == 0 {
            return Err(win32_error("query the Win32 window rectangle"));
        }
        from_rect(bounds).ok_or_else(|| {
            NativeError("Win32 window rectangle is outside the supported range".into())
        })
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
                index: areas.len(),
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
        areas.sort_by_key(|area| (area.rect.x, area.rect.y, area.rect.width, area.rect.height));
        for (index, area) in areas.iter_mut().enumerate() {
            area.index = index;
        }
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
    use crate::system::{Eligibility, SkipReason, WorkAreaSource};

    use super::*;

    fn normal_facts() -> NativeWindowFacts {
        NativeWindowFacts {
            current_process: false,
            visible: true,
            top_level: true,
            minimized: false,
            maximized: false,
            owned: false,
            tool_window: false,
            no_activate: false,
            dialog: false,
        }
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
                index: 3,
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
                        index: 3,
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
                        index: 3,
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
