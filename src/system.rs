//! Platform-facing window-system port.

use crate::application::Rect;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActiveWindow {
    pub window: u32,
    pub eligible: bool,
    pub client_geometry: Rect,
    pub outer_geometry: Rect,
}

/// A move expressed in the two coordinate domains required by EWMH.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MoveTarget {
    pub outer_x: i32,
    pub outer_y: i32,
    pub client_width: u32,
    pub client_height: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum SystemError {
    #[error("{0}")]
    X11(String),
}

/// The effects needed by the application service. Implementations must not
/// own active/paused state or centering policy.
pub trait WindowSystem {
    fn snapshot_active_window(&self) -> Result<Option<ActiveWindow>, SystemError>;
    fn current_work_area(&self) -> Result<Rect, SystemError>;
    fn work_area_containing(&self, _outer: Rect) -> Option<Rect> {
        None
    }
    fn move_window_keep_size(&self, window: u32, target: MoveTarget) -> Result<(), SystemError>;
}
