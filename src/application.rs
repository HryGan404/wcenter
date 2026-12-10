//! The single application-service seam used by every adapter.

use std::sync::{Mutex, MutexGuard};

use crate::autostart::{Autostart, AutostartError};
use crate::system::{MoveTarget, SystemError, WindowSystem};

/// The fixed public trigger. It is deliberately not configurable.
pub const TRIGGER_LABEL: &str = "Ctrl+Alt+C";

/// User-visible state reported by `wcenter status`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunState {
    Active,
    Paused,
}

/// The service-facing description of one Trigger action.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TriggerOutcome {
    pub window: u32,
    pub original: Rect,
    pub target: Rect,
}

/// A position and size in the coordinate space named by the containing type.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// A rectangle. A Window's outer frame and client geometry use this shape.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn intersects(self, other: Self) -> bool {
        i64::from(self.x) < i64::from(other.x) + i64::from(other.width)
            && i64::from(other.x) < i64::from(self.x) + i64::from(self.width)
            && i64::from(self.y) < i64::from(other.y) + i64::from(other.height)
            && i64::from(other.y) < i64::from(self.y) + i64::from(self.height)
    }

    pub fn center(self) -> Point {
        Point {
            x: self.x + (self.width as i32 / 2),
            y: self.y + (self.height as i32 / 2),
        }
    }
}

/// Errors returned by a service request.
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("window system operation failed: {0}")]
    WindowSystem(#[from] SystemError),
    #[error("autostart operation failed: {0}")]
    Autostart(#[from] AutostartError),
    #[error("the window system reported no active window")]
    NoActiveWindow,
}

/// A request accepted by the service. Control adapters map directly onto these.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Pause,
    Resume,
    Status,
    Autostart(AutostartRequest),
    Trigger,
    Quit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutostartRequest {
    On,
    Off,
    Status,
}

/// Observable result for a control request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Response {
    Paused,
    Resumed,
    Status { state: RunState, autostart: bool },
    Autostart(bool),
    Centered(Option<TriggerOutcome>),
    Quit,
}

/// The service is the only owner of active/paused state and Trigger policy.
pub struct ApplicationService<W> {
    window_system: W,
    autostart: Box<dyn Autostart + Send + Sync>,
    state: Mutex<RunState>,
}

impl<W> ApplicationService<W>
where
    W: WindowSystem,
{
    pub fn new<A>(window_system: W, autostart: A) -> Self
    where
        A: Autostart + Send + Sync + 'static,
    {
        Self {
            window_system,
            autostart: Box::new(autostart),
            state: Mutex::new(RunState::Active),
        }
    }

    pub fn state(&self) -> RunState {
        *state_lock(&self.state)
    }

    pub fn window_system(&self) -> &W {
        &self.window_system
    }

    pub fn status(&self) -> Result<Response, ServiceError> {
        Ok(Response::Status {
            state: self.state(),
            autostart: self.autostart.status()?,
        })
    }

    pub fn pause(&self) -> Response {
        *state_lock(&self.state) = RunState::Paused;
        Response::Paused
    }

    pub fn resume(&self) -> Response {
        *state_lock(&self.state) = RunState::Active;
        Response::Resumed
    }

    pub fn autostart(&self, request: AutostartRequest) -> Result<Response, ServiceError> {
        match request {
            AutostartRequest::On => self.autostart.enable()?,
            AutostartRequest::Off => self.autostart.disable()?,
            AutostartRequest::Status => {}
        }
        Ok(Response::Autostart(self.autostart.status()?))
    }

    /// Handles exactly one Trigger event. The active-window snapshot is taken
    /// here, on every press, and never during service construction.
    pub fn trigger(&self) -> Result<Response, ServiceError> {
        if self.state() == RunState::Paused {
            return Ok(Response::Centered(None));
        }

        let snapshot = self.window_system.snapshot_active_window()?;
        let Some(snapshot) = snapshot else {
            return Ok(Response::Centered(None));
        };
        if !snapshot.eligible {
            return Ok(Response::Centered(None));
        }
        let work_area = match self
            .window_system
            .work_area_containing(snapshot.outer_geometry)
        {
            Some(work_area) => work_area,
            None => self.window_system.current_work_area()?,
        };
        let target = center(work_area, snapshot.outer_geometry);
        let move_target = MoveTarget {
            outer_x: target.x,
            outer_y: target.y,
            client_width: snapshot.client_geometry.width,
            client_height: snapshot.client_geometry.height,
        };
        self.window_system
            .move_window_keep_size(snapshot.window, move_target)?;
        Ok(Response::Centered(Some(TriggerOutcome {
            window: snapshot.window,
            original: snapshot.outer_geometry,
            target,
        })))
    }

    pub fn request(&self, request: Request) -> Result<Response, ServiceError> {
        match request {
            Request::Pause => Ok(self.pause()),
            Request::Resume => Ok(self.resume()),
            Request::Status => self.status(),
            Request::Autostart(request) => self.autostart(request),
            Request::Trigger => self.trigger(),
            Request::Quit => Ok(Response::Quit),
        }
    }
}

fn state_lock(state: &Mutex<RunState>) -> MutexGuard<'_, RunState> {
    state.lock().expect("application state mutex poisoned")
}

/// Center an outer frame in a work area using integer floor division.
pub fn center(work_area: Rect, outer: Rect) -> Rect {
    let target_x = work_area.x + floor_half((work_area.width as i64) - i64::from(outer.width));
    let target_y = work_area.y + floor_half((work_area.height as i64) - i64::from(outer.height));
    Rect {
        x: target_x,
        y: target_y,
        width: outer.width,
        height: outer.height,
    }
}

fn floor_half(value: i64) -> i32 {
    value
        .div_euclid(2)
        .try_into()
        .expect("centering coordinate exceeds i32 range")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autostart::{Autostart, AutostartError};
    use crate::system::{ActiveWindow, MoveTarget, SystemError};
    use std::cell::RefCell;
    use std::sync::Mutex;

    struct FakeAutostart {
        enabled: Mutex<bool>,
        fail_enable: bool,
        fail_disable: bool,
    }

    impl FakeAutostart {
        fn disabled() -> Self {
            Self {
                enabled: Mutex::new(false),
                fail_enable: false,
                fail_disable: false,
            }
        }

        fn enabled() -> Self {
            Self {
                enabled: Mutex::new(true),
                ..Self::disabled()
            }
        }

        fn failing_enable() -> Self {
            Self {
                fail_enable: true,
                ..Self::disabled()
            }
        }

        fn failing_disable() -> Self {
            Self {
                enabled: Mutex::new(true),
                fail_disable: true,
                ..Self::disabled()
            }
        }
    }

    impl Autostart for FakeAutostart {
        fn status(&self) -> Result<bool, AutostartError> {
            Ok(*self.enabled.lock().expect("fake autostart mutex poisoned"))
        }

        fn enable(&self) -> Result<(), AutostartError> {
            if self.fail_enable {
                return Err(AutostartError::Io {
                    operation: "write",
                    path: "fake.desktop".into(),
                    source: std::io::Error::other("write refused"),
                });
            }
            *self.enabled.lock().expect("fake autostart mutex poisoned") = true;
            Ok(())
        }

        fn disable(&self) -> Result<(), AutostartError> {
            if self.fail_disable {
                return Err(AutostartError::Io {
                    operation: "remove",
                    path: "fake.desktop".into(),
                    source: std::io::Error::other("remove refused"),
                });
            }
            *self.enabled.lock().expect("fake autostart mutex poisoned") = false;
            Ok(())
        }
    }

    struct FakeWindowSystem {
        snapshot: Option<ActiveWindow>,
        work_area: Option<Rect>,
        work_area_error: bool,
        snapshots: RefCell<u32>,
        moves: RefCell<Vec<(u32, MoveTarget)>>,
    }

    impl FakeWindowSystem {
        fn new(snapshot: ActiveWindow) -> Self {
            Self {
                snapshot: Some(snapshot),
                work_area: None,
                work_area_error: false,
                snapshots: RefCell::new(0),
                moves: RefCell::new(Vec::new()),
            }
        }
    }

    impl WindowSystem for FakeWindowSystem {
        fn snapshot_active_window(&self) -> Result<Option<ActiveWindow>, SystemError> {
            *self.snapshots.borrow_mut() += 1;
            Ok(self.snapshot)
        }

        fn current_work_area(&self) -> Result<Rect, SystemError> {
            if self.work_area_error {
                return Err(SystemError::X11("current work area unavailable".into()));
            }
            Ok(self.work_area.unwrap_or(Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            }))
        }

        fn move_window_keep_size(
            &self,
            window: u32,
            target: MoveTarget,
        ) -> Result<(), SystemError> {
            self.moves.borrow_mut().push((window, target));
            Ok(())
        }
    }

    #[test]
    fn trigger_centers_outer_frame_and_keeps_original_client_size() {
        let fake = FakeWindowSystem {
            snapshot: Some(ActiveWindow {
                window: 42,
                eligible: true,
                client_geometry: Rect {
                    x: 20,
                    y: 40,
                    width: 500,
                    height: 300,
                },
                outer_geometry: Rect {
                    x: 10,
                    y: 3,
                    width: 520,
                    height: 355,
                },
            }),
            work_area: Some(Rect {
                x: 0,
                y: 0,
                width: 1000,
                height: 800,
            }),
            work_area_error: false,
            snapshots: RefCell::new(0),
            moves: RefCell::new(Vec::new()),
        };
        let service = ApplicationService::new(fake, FakeAutostart::disabled());

        let response = service.trigger().expect("trigger succeeds");

        assert_eq!(
            response,
            Response::Centered(Some(TriggerOutcome {
                window: 42,
                original: Rect {
                    x: 10,
                    y: 3,
                    width: 520,
                    height: 355,
                },
                target: Rect {
                    x: 240,
                    y: 222,
                    width: 520,
                    height: 355,
                },
            }))
        );
        assert_eq!(*service.window_system.snapshots.borrow(), 1);
        assert_eq!(
            *service.window_system.moves.borrow(),
            vec![(
                42,
                MoveTarget {
                    outer_x: 240,
                    outer_y: 222,
                    client_width: 500,
                    client_height: 300,
                }
            )]
        );
    }

    #[test]
    fn every_active_trigger_takes_a_fresh_active_window_snapshot() {
        let fake = FakeWindowSystem::new(ActiveWindow {
            window: 42,
            eligible: true,
            client_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
            outer_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
        });
        let service = ApplicationService::new(fake, FakeAutostart::disabled());

        service.trigger().expect("first trigger succeeds");
        service.trigger().expect("second trigger succeeds");

        assert_eq!(*service.window_system.snapshots.borrow(), 2);
        assert_eq!(
            *service.window_system.moves.borrow(),
            vec![
                (
                    42,
                    MoveTarget {
                        outer_x: 0,
                        outer_y: 25,
                        client_width: 100,
                        client_height: 50,
                    }
                ),
                (
                    42,
                    MoveTarget {
                        outer_x: 0,
                        outer_y: 25,
                        client_width: 100,
                        client_height: 50,
                    }
                ),
            ]
        );
    }

    #[test]
    fn paused_trigger_does_not_take_a_snapshot_or_move_a_window() {
        let fake = FakeWindowSystem::new(ActiveWindow {
            window: 42,
            eligible: true,
            client_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
            outer_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
        });
        let service = ApplicationService::new(fake, FakeAutostart::disabled());
        assert_eq!(service.pause(), Response::Paused);

        assert_eq!(
            service.trigger().expect("paused trigger is ignored"),
            Response::Centered(None)
        );
        assert_eq!(*service.window_system.snapshots.borrow(), 0);
        assert!(service.window_system.moves.borrow().is_empty());
    }

    #[test]
    fn pause_and_resume_are_idempotent_without_touching_the_window_system() {
        let fake = FakeWindowSystem::new(ActiveWindow {
            window: 42,
            eligible: true,
            client_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
            outer_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
        });
        let service = ApplicationService::new(fake, FakeAutostart::disabled());

        assert_eq!(service.pause(), Response::Paused);
        assert_eq!(service.pause(), Response::Paused);
        assert_eq!(service.state(), RunState::Paused);
        assert_eq!(service.resume(), Response::Resumed);
        assert_eq!(service.resume(), Response::Resumed);
        assert_eq!(service.state(), RunState::Active);
        assert_eq!(*service.window_system.snapshots.borrow(), 0);
        assert!(service.window_system.moves.borrow().is_empty());
    }

    #[test]
    fn work_area_failure_is_propagated_without_moving_the_window() {
        let fake = FakeWindowSystem {
            snapshot: Some(ActiveWindow {
                window: 42,
                eligible: true,
                client_geometry: Rect {
                    x: 10,
                    y: 20,
                    width: 100,
                    height: 50,
                },
                outer_geometry: Rect {
                    x: 10,
                    y: 20,
                    width: 100,
                    height: 50,
                },
            }),
            work_area: None,
            work_area_error: true,
            snapshots: RefCell::new(0),
            moves: RefCell::new(Vec::new()),
        };
        let service = ApplicationService::new(fake, FakeAutostart::disabled());

        let error = service
            .trigger()
            .expect_err("work-area failure must propagate");

        assert_eq!(
            error.to_string(),
            "window system operation failed: current work area unavailable"
        );
        assert!(service.window_system.moves.borrow().is_empty());
    }

    #[test]
    fn ineligible_window_is_skipped_without_moving() {
        let fake = FakeWindowSystem::new(ActiveWindow {
            window: 42,
            eligible: false,
            client_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
            outer_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
        });
        let service = ApplicationService::new(fake, FakeAutostart::disabled());

        assert_eq!(
            service.trigger().expect("ineligible trigger is ignored"),
            Response::Centered(None)
        );
        assert_eq!(*service.window_system.snapshots.borrow(), 1);
        assert!(service.window_system.moves.borrow().is_empty());
    }

    #[test]
    fn centering_uses_integer_floor_and_allows_negative_coordinates() {
        assert_eq!(
            center(
                Rect {
                    x: -100,
                    y: -100,
                    width: 101,
                    height: 101,
                },
                Rect {
                    x: 0,
                    y: 0,
                    width: 100,
                    height: 100,
                },
            ),
            Rect {
                x: -100,
                y: -100,
                width: 100,
                height: 100,
            }
        );
    }

    #[test]
    fn centering_oversized_window_allows_equal_overflow() {
        assert_eq!(
            center(
                Rect {
                    x: 0,
                    y: 0,
                    width: 101,
                    height: 100,
                },
                Rect {
                    x: 0,
                    y: 0,
                    width: 200,
                    height: 300,
                },
            ),
            Rect {
                x: -50,
                y: -100,
                width: 200,
                height: 300,
            }
        );
    }

    #[test]
    fn status_reads_autostart_from_the_effect_port() {
        let window_system = FakeWindowSystem::new(ActiveWindow {
            window: 42,
            eligible: true,
            client_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
            outer_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
        });
        let service = ApplicationService::new(window_system, FakeAutostart::enabled());

        assert_eq!(
            service.status().expect("status succeeds"),
            Response::Status {
                state: RunState::Active,
                autostart: true,
            }
        );
    }

    #[test]
    fn autostart_requests_create_read_and_remove_the_effect_state() {
        let window_system = FakeWindowSystem::new(ActiveWindow {
            window: 42,
            eligible: true,
            client_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
            outer_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
        });
        let service = ApplicationService::new(window_system, FakeAutostart::disabled());

        assert_eq!(
            service
                .request(Request::Autostart(AutostartRequest::On))
                .expect("enable succeeds"),
            Response::Autostart(true)
        );
        assert_eq!(
            service
                .request(Request::Autostart(AutostartRequest::Status))
                .expect("status succeeds"),
            Response::Autostart(true)
        );
        assert_eq!(
            service
                .request(Request::Autostart(AutostartRequest::Off))
                .expect("disable succeeds"),
            Response::Autostart(false)
        );
    }

    #[test]
    fn autostart_failures_preserve_the_actual_effect_state() {
        let enabled_window_system = FakeWindowSystem::new(ActiveWindow {
            window: 42,
            eligible: true,
            client_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
            outer_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
        });
        let enabled =
            ApplicationService::new(enabled_window_system, FakeAutostart::failing_disable());
        assert!(matches!(
            enabled.request(Request::Autostart(AutostartRequest::Off)),
            Err(ServiceError::Autostart(_))
        ));
        assert_eq!(
            enabled
                .request(Request::Autostart(AutostartRequest::Status))
                .expect("status after failed disable"),
            Response::Autostart(true)
        );

        let disabled_window_system = FakeWindowSystem::new(ActiveWindow {
            window: 42,
            eligible: true,
            client_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
            outer_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
        });
        let disabled =
            ApplicationService::new(disabled_window_system, FakeAutostart::failing_enable());
        assert!(matches!(
            disabled.request(Request::Autostart(AutostartRequest::On)),
            Err(ServiceError::Autostart(_))
        ));
        assert_eq!(
            disabled
                .request(Request::Autostart(AutostartRequest::Status))
                .expect("status after failed enable"),
            Response::Autostart(false)
        );
    }

    #[test]
    fn quit_does_not_touch_autostart() {
        let window_system = FakeWindowSystem::new(ActiveWindow {
            window: 42,
            eligible: true,
            client_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
            outer_geometry: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 50,
            },
        });
        let service = ApplicationService::new(window_system, FakeAutostart::enabled());

        assert_eq!(
            service.request(Request::Quit).expect("quit succeeds"),
            Response::Quit
        );
        assert_eq!(
            service
                .request(Request::Autostart(AutostartRequest::Status))
                .expect("autostart remains readable"),
            Response::Autostart(true)
        );
    }
}
