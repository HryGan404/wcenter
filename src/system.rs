//! Platform-facing window-system port.

use crate::application::Rect;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActiveWindow {
    pub window: u32,
    pub eligible: bool,
    pub geometry: Rect,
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
    fn move_window_keep_size(&self, window: u32, target: Rect) -> Result<(), SystemError>;
}
