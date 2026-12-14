//! Platform-facing window-system port.

use crate::application::Rect;
use std::sync::Arc;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CurrentWindow {
    pub window: u32,
    pub eligibility: Eligibility,
    pub client_geometry: Rect,
    pub outer_geometry: Rect,
    pub frame_extents: FrameExtents,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FrameExtents {
    pub left: u32,
    pub right: u32,
    pub top: u32,
    pub bottom: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Eligibility {
    Eligible,
    Ineligible(SkipReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeWindowFacts {
    pub current_process: bool,
    pub visible: bool,
    pub cloaked: bool,
    pub top_level: bool,
    pub nonzero_size: bool,
    pub frameless: bool,
    pub minimized: bool,
    pub maximized: bool,
    pub outer_frame: Option<Rect>,
    pub monitor: Option<Rect>,
    pub owned: bool,
    pub tool_window: bool,
    pub no_activate: bool,
    pub dialog: bool,
    pub shell: WindowShell,
    pub same_session: bool,
    pub integrity: IntegrityRelation,
}

impl NativeWindowFacts {
    pub const APPLICATION: Self = Self {
        current_process: false,
        visible: true,
        cloaked: false,
        top_level: true,
        nonzero_size: true,
        frameless: false,
        minimized: false,
        maximized: false,
        outer_frame: None,
        monitor: None,
        owned: false,
        tool_window: false,
        no_activate: false,
        dialog: false,
        shell: WindowShell::Application,
        same_session: true,
        integrity: IntegrityRelation::Equal,
    };
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WindowShell {
    #[default]
    Application,
    ExplorerFile,
    UwpWinUi,
    SystemUi,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum IntegrityRelation {
    #[default]
    Equal,
    TargetHigher,
    TargetLower,
    Unknown,
}

pub fn classify_application(facts: &NativeWindowFacts) -> Eligibility {
    if facts.current_process {
        Eligibility::Ineligible(SkipReason::SelfWindow)
    } else if !facts.visible {
        Eligibility::Ineligible(SkipReason::Hidden)
    } else if facts.cloaked {
        Eligibility::Ineligible(SkipReason::Cloaked)
    } else if !facts.top_level {
        Eligibility::Ineligible(SkipReason::NonNormalType)
    } else if !facts.nonzero_size {
        Eligibility::Ineligible(SkipReason::EmptyGeometry)
    } else if facts.minimized {
        Eligibility::Ineligible(SkipReason::Minimized)
    } else if facts.maximized {
        Eligibility::Ineligible(SkipReason::Maximized)
    } else if fullscreen_frame(facts.outer_frame, facts.monitor) {
        Eligibility::Ineligible(SkipReason::Fullscreen)
    } else if facts.shell == WindowShell::SystemUi {
        Eligibility::Ineligible(SkipReason::ShellSurface)
    } else if facts.owned {
        Eligibility::Ineligible(SkipReason::Owned)
    } else if facts.dialog {
        Eligibility::Ineligible(SkipReason::Dialog)
    } else if facts.tool_window {
        Eligibility::Ineligible(SkipReason::Utility)
    } else if facts.no_activate {
        Eligibility::Ineligible(SkipReason::NoActivate)
    } else if !facts.same_session {
        Eligibility::Ineligible(SkipReason::DifferentSession)
    } else if matches!(
        facts.integrity,
        IntegrityRelation::TargetHigher | IntegrityRelation::Unknown
    ) {
        Eligibility::Ineligible(SkipReason::PermissionRestricted)
    } else {
        Eligibility::Eligible
    }
}

const FULLSCREEN_TOLERANCE: i64 = 1;

/// A window is fullscreen only when all four DWM visible-frame edges are
/// within one pixel of one Display's `rcMonitor`.
///
/// This deliberately does not consult `rcWork` or the window style: an
/// auto-hidden taskbar must not hide a real fullscreen window, and frameless
/// normal windows must remain eligible. A window larger than or spanning a
/// Display exceeds the near-exact tolerance and is therefore not classified
/// as fullscreen.
fn fullscreen_frame(window: Option<Rect>, monitor: Option<Rect>) -> bool {
    let (Some(window), Some(monitor)) = (window, monitor) else {
        return false;
    };
    let left = i64::from(window.x) - i64::from(monitor.x);
    let top = i64::from(window.y) - i64::from(monitor.y);
    let right = (i64::from(window.x) + i64::from(window.width))
        - (i64::from(monitor.x) + i64::from(monitor.width));
    let bottom = (i64::from(window.y) + i64::from(window.height))
        - (i64::from(monitor.y) + i64::from(monitor.height));
    [left, top, right, bottom]
        .into_iter()
        .all(|offset| offset.abs() <= FULLSCREEN_TOLERANCE)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkipReason {
    SelfWindow,
    NotInClientList,
    NotMapped,
    Hidden,
    Minimized,
    Maximized,
    Cloaked,
    EmptyGeometry,
    Fullscreen,
    Dialog,
    Owned,
    NoActivate,
    ShellSurface,
    DifferentSession,
    PermissionRestricted,
    Desktop,
    Dock,
    Toolbar,
    Menu,
    Utility,
    Splash,
    DropdownMenu,
    PopupMenu,
    Tooltip,
    Notification,
    Combo,
    Dnd,
    NonNormalType,
    MoveNotAllowed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkAreaCandidate {
    pub index: usize,
    pub rect: Rect,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkAreaSource {
    GtkPerDesktop,
    NetCurrentDesktop,
    WindowsMonitor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkAreaSourceFallback {
    GtkMissing,
    GtkMalformed,
    GtkUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkAreaSnapshot {
    pub candidates: Vec<WorkAreaCandidate>,
    pub primary_index: Option<usize>,
    pub source: WorkAreaSource,
    pub source_fallback: Option<WorkAreaSourceFallback>,
    pub diagnostics: Vec<SystemDiagnostic>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SystemDiagnostic {
    WorkAreaFallback(String),
    PrimaryWorkAreaUnavailable(String),
}

impl WorkAreaSnapshot {
    pub fn stable_candidate(&self) -> Option<WorkAreaCandidate> {
        let mut sorted = self.candidates.to_vec();
        sorted.sort_by_key(|candidate| candidate.index);
        let primary = self.primary_index.and_then(|index| {
            sorted
                .iter()
                .copied()
                .find(|candidate| candidate.index == index)
        });
        primary.or_else(|| sorted.first().copied())
    }
}

/// A move expressed in the two coordinate domains required by EWMH.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MoveTarget {
    pub outer_x: i32,
    pub outer_y: i32,
    pub client_width: u32,
    pub client_height: u32,
    pub frame_extents: FrameExtents,
}

#[derive(Debug, thiserror::Error)]
pub enum SystemError {
    #[error("{0}")]
    WindowSystem(String),
}

/// The effects needed by the application service. Implementations must not
/// own Active/Paused state or centering policy.
pub trait WindowSystem {
    fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError>;
    fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError>;
    fn move_window_keep_size(&self, window: u32, target: MoveTarget) -> Result<(), SystemError>;
}

impl<T> WindowSystem for Arc<T>
where
    T: WindowSystem + ?Sized,
{
    fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError> {
        (**self).snapshot_current_window()
    }

    fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError> {
        (**self).work_areas()
    }

    fn move_window_keep_size(&self, window: u32, target: MoveTarget) -> Result<(), SystemError> {
        (**self).move_window_keep_size(window, target)
    }
}
