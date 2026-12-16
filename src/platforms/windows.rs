//! Native Windows integration.

pub mod autostart;
pub mod cli;
pub mod control;
pub mod diagnostics;
pub mod hotkey;
pub mod installer;
pub mod path;
pub mod runtime;
pub mod tray;
pub mod window;

#[cfg(any(test, all(feature = "windows-test-runtime", debug_assertions)))]
pub(crate) mod test_support {
    use crate::effects::autostart::{Autostart, AutostartError};
    #[cfg(test)]
    use crate::system::{MoveTarget, SystemError, WindowSystem, WorkAreaSnapshot};

    #[cfg(test)]
    pub(crate) struct NoopWindowSystem;

    #[cfg(test)]
    impl WindowSystem for NoopWindowSystem {
        fn snapshot_current_window(
            &self,
        ) -> Result<Option<crate::system::CurrentWindow>, SystemError> {
            Ok(None)
        }

        fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError> {
            unreachable!("a no-current-window trigger must not read Work areas")
        }

        fn move_window_keep_size(
            &self,
            _window: usize,
            _target: MoveTarget,
        ) -> Result<(), SystemError> {
            unreachable!("a no-current-window trigger must not place a window")
        }
    }

    pub(crate) struct DisabledAutostart;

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
}
