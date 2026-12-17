//! The single application-service seam used by every adapter.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::effects::autostart::{Autostart, AutostartError};
use crate::effects::diagnostics::{Diagnostics, NoopDiagnostics};
use crate::system::{
    Eligibility, MoveTarget, SkipReason as WindowSkipReason, SystemDiagnostic, SystemError,
    WindowSystem, WorkAreaCandidate, WorkAreaSnapshot,
};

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
    pub window: usize,
    pub original: Rect,
    pub target: Rect,
    pub work_area: WorkAreaSelection,
    pub work_area_source: crate::system::WorkAreaSource,
    pub work_area_source_fallback: Option<crate::system::WorkAreaSourceFallback>,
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

    pub fn intersection_area(self, other: Self) -> u128 {
        let left = i64::from(self.x).max(i64::from(other.x));
        let top = i64::from(self.y).max(i64::from(other.y));
        let right = (i64::from(self.x) + i64::from(self.width))
            .min(i64::from(other.x) + i64::from(other.width));
        let bottom = (i64::from(self.y) + i64::from(self.height))
            .min(i64::from(other.y) + i64::from(other.height));
        let width = (right - left).max(0) as u128;
        let height = (bottom - top).max(0) as u128;
        width * height
    }
}

impl TriggerSkip {
    pub fn diagnostic(self) -> String {
        match self {
            Self::Paused => "paused".into(),
            Self::NoCurrentWindow => "no current window".into(),
            Self::IneligibleWindow { window, reason } => {
                format!("ineligible window={window}: {reason:?}")
            }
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
    #[error("the window system reported no Work area candidates")]
    NoWorkArea,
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
    Skipped(TriggerSkip),
    Quit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TriggerSkip {
    Paused,
    NoCurrentWindow,
    IneligibleWindow {
        window: usize,
        reason: WindowSkipReason,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkAreaSelectionFallback {
    ZeroIntersection,
    Tie,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkAreaSelection {
    pub candidate: WorkAreaCandidate,
    pub fallback: Option<WorkAreaSelectionFallback>,
}

/// The service is the only owner of Active/Paused state, lifecycle policy, and
/// Trigger policy.
pub struct ApplicationService<W> {
    window_system: W,
    autostart: Box<dyn Autostart + Send + Sync>,
    diagnostics: Arc<dyn Diagnostics + Send + Sync>,
    shutdown: Arc<ShutdownEffect>,
    state: Mutex<RunState>,
}

/// One-shot lifecycle control exposed by the application service. Every adapter
/// submits Quit through the service and observes this same control.
#[derive(Debug, Default)]
pub struct ShutdownEffect {
    requested: AtomicBool,
}

impl ShutdownEffect {
    pub fn requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    fn request(&self) {
        self.requested.store(true, Ordering::Release);
    }
}

impl<W> ApplicationService<W>
where
    W: WindowSystem,
{
    pub fn new<A>(window_system: W, autostart: A) -> Self
    where
        A: Autostart + Send + Sync + 'static,
    {
        Self::with_diagnostics(window_system, autostart, NoopDiagnostics)
    }

    pub fn with_diagnostics<A, D>(window_system: W, autostart: A, diagnostics: D) -> Self
    where
        A: Autostart + Send + Sync + 'static,
        D: Diagnostics + Send + Sync + 'static,
    {
        Self::with_effects(
            window_system,
            autostart,
            Arc::new(diagnostics),
            Arc::new(ShutdownEffect::default()),
        )
    }

    pub fn with_effects<A>(
        window_system: W,
        autostart: A,
        diagnostics: Arc<dyn Diagnostics + Send + Sync>,
        shutdown: Arc<ShutdownEffect>,
    ) -> Self
    where
        A: Autostart + Send + Sync + 'static,
    {
        Self {
            window_system,
            autostart: Box::new(autostart),
            diagnostics,
            shutdown,
            state: Mutex::new(RunState::Active),
        }
    }

    pub fn state(&self) -> RunState {
        *state_lock(&self.state)
    }

    pub fn window_system(&self) -> &W {
        &self.window_system
    }

    pub fn diagnostics(&self) -> &(dyn Diagnostics + Send + Sync) {
        self.diagnostics.as_ref()
    }

    pub fn shutdown(&self) -> &ShutdownEffect {
        &self.shutdown
    }

    pub fn status(&self) -> Result<Response, ServiceError> {
        Ok(Response::Status {
            state: self.state(),
            autostart: self.autostart_status()?,
        })
    }

    pub fn pause(&self) -> Response {
        let mut state = state_lock(&self.state);
        if *state != RunState::Paused {
            *state = RunState::Paused;
            self.diagnostics.paused();
        }
        Response::Paused
    }

    pub fn resume(&self) -> Response {
        let mut state = state_lock(&self.state);
        if *state != RunState::Active {
            *state = RunState::Active;
            self.diagnostics.resumed();
        }
        Response::Resumed
    }

    pub fn autostart(&self, request: AutostartRequest) -> Result<Response, ServiceError> {
        match request {
            AutostartRequest::On => self
                .autostart
                .enable()
                .map_err(|error| self.autostart_failure(error))?,
            AutostartRequest::Off => self
                .autostart
                .disable()
                .map_err(|error| self.autostart_failure(error))?,
            AutostartRequest::Status => return self.autostart_status().map(Response::Autostart),
        }
        // A conflict during post-write verification must still fail the command.
        self.autostart
            .status()
            .map(Response::Autostart)
            .map_err(|error| self.autostart_failure(error))
    }

    /// Handles exactly one Trigger event. The current-window snapshot is taken
    /// here, on every press, and never during service construction.
    pub fn trigger(&self) -> Result<Response, ServiceError> {
        self.try_trigger().inspect_err(|error| {
            self.diagnostics.window_system_error(&error.to_string());
        })
    }

    fn try_trigger(&self) -> Result<Response, ServiceError> {
        if self.state() == RunState::Paused {
            let reason = TriggerSkip::Paused.diagnostic();
            self.diagnostics.trigger_skipped(None, &reason);
            return Ok(Response::Skipped(TriggerSkip::Paused));
        }

        let snapshot = self.window_system.snapshot_current_window()?;
        let Some(snapshot) = snapshot else {
            let reason = TriggerSkip::NoCurrentWindow.diagnostic();
            self.diagnostics.trigger_skipped(None, &reason);
            return Ok(Response::Skipped(TriggerSkip::NoCurrentWindow));
        };
        if let Eligibility::Ineligible(reason) = snapshot.eligibility {
            let diagnostic = TriggerSkip::IneligibleWindow {
                window: snapshot.window,
                reason,
            }
            .diagnostic();
            self.diagnostics
                .trigger_skipped(Some(snapshot.window), &diagnostic);
            return Ok(Response::Skipped(TriggerSkip::IneligibleWindow {
                window: snapshot.window,
                reason,
            }));
        }
        let work_areas = self.window_system.work_areas()?;
        self.record_system_diagnostics(&work_areas.diagnostics);
        let selection = select_work_area(&work_areas, snapshot.outer_geometry)?;
        let work_area = selection.candidate.rect;
        let target = center(work_area, snapshot.outer_geometry);
        let move_target = MoveTarget {
            outer_x: target.x,
            outer_y: target.y,
            client_width: snapshot.client_geometry.width,
            client_height: snapshot.client_geometry.height,
            frame_extents: snapshot.frame_extents,
        };
        self.window_system
            .move_window_keep_size(snapshot.window, move_target)?;
        self.diagnostics.trigger_succeeded(TriggerOutcome {
            window: snapshot.window,
            original: snapshot.outer_geometry,
            target,
            work_area: selection,
            work_area_source: work_areas.source,
            work_area_source_fallback: work_areas.source_fallback,
        });
        Ok(Response::Centered(Some(TriggerOutcome {
            window: snapshot.window,
            original: snapshot.outer_geometry,
            target,
            work_area: selection,
            work_area_source: work_areas.source,
            work_area_source_fallback: work_areas.source_fallback,
        })))
    }

    pub fn started(&self) {
        self.diagnostics.started();
        self.diagnostics.trigger_registered();
    }

    pub fn stopped(&self) {
        self.diagnostics.stopped();
    }

    fn autostart_status(&self) -> Result<bool, ServiceError> {
        match self.autostart.status() {
            // An unrelated entry cannot enable managed Autostart. Keep the
            // conflict visible in diagnostics and reject writes as before.
            Err(error @ AutostartError::UnmanagedValue(_)) => {
                self.diagnostics.autostart_error(&error.to_string());
                Ok(false)
            }
            result => result.map_err(|error| self.autostart_failure(error)),
        }
    }

    fn autostart_failure(&self, error: AutostartError) -> ServiceError {
        self.diagnostics.autostart_error(&error.to_string());
        ServiceError::Autostart(error)
    }

    fn record_system_diagnostics(&self, diagnostics: &[SystemDiagnostic]) {
        for diagnostic in diagnostics {
            match diagnostic {
                SystemDiagnostic::WorkAreaFallback(message)
                | SystemDiagnostic::PrimaryWorkAreaUnavailable(message) => {
                    self.diagnostics.window_system_warning(message);
                }
            }
        }
    }

    pub fn request(&self, request: Request) -> Result<Response, ServiceError> {
        match request {
            Request::Pause => Ok(self.pause()),
            Request::Resume => Ok(self.resume()),
            Request::Status => self.status(),
            Request::Autostart(request) => self.autostart(request),
            Request::Trigger => self.trigger(),
            Request::Quit => {
                self.shutdown.request();
                Ok(Response::Quit)
            }
        }
    }
}

pub fn select_work_area(
    snapshot: &WorkAreaSnapshot,
    outer: Rect,
) -> Result<WorkAreaSelection, ServiceError> {
    let mut by_intersection = snapshot
        .candidates
        .iter()
        .copied()
        .map(|candidate| (candidate, candidate.rect.intersection_area(outer)))
        .collect::<Vec<_>>();
    by_intersection.sort_by_key(|(candidate, _)| candidate.index);
    let Some(maximum) = by_intersection
        .iter()
        .map(|(_, intersection)| *intersection)
        .max()
    else {
        return Err(ServiceError::NoWorkArea);
    };
    if maximum > 0 {
        let leaders = by_intersection
            .iter()
            .filter(|(_, intersection)| *intersection == maximum)
            .map(|(candidate, _)| *candidate)
            .collect::<Vec<_>>();
        if leaders.len() == 1 {
            return Ok(WorkAreaSelection {
                candidate: leaders[0],
                fallback: None,
            });
        }
        if let Some(primary) = snapshot.primary_index.and_then(|index| {
            leaders
                .iter()
                .find(|candidate| candidate.index == index)
                .copied()
        }) {
            return Ok(WorkAreaSelection {
                candidate: primary,
                fallback: Some(WorkAreaSelectionFallback::Tie),
            });
        }
        return Ok(WorkAreaSelection {
            candidate: leaders[0],
            fallback: Some(WorkAreaSelectionFallback::Tie),
        });
    }

    Ok(WorkAreaSelection {
        candidate: snapshot
            .stable_candidate()
            .ok_or(ServiceError::NoWorkArea)?,
        fallback: Some(WorkAreaSelectionFallback::ZeroIntersection),
    })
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
    use crate::effects::autostart::{Autostart, AutostartError};
    use crate::effects::diagnostics::Diagnostics;
    use crate::system::{CurrentWindow, FrameExtents, MoveTarget, SystemError};
    use std::cell::RefCell;
    use std::sync::Mutex;

    struct FakeAutostart {
        enabled: Mutex<bool>,
        fail_enable: bool,
        fail_disable: bool,
    }

    #[derive(Default)]
    struct FakeDiagnostics {
        messages: Mutex<Vec<String>>,
    }

    impl FakeDiagnostics {
        fn messages(&self) -> Vec<String> {
            self.messages
                .lock()
                .expect("fake diagnostics mutex poisoned")
                .clone()
        }

        fn record(&self, message: impl Into<String>) {
            self.messages
                .lock()
                .expect("fake diagnostics mutex poisoned")
                .push(message.into());
        }
    }

    impl Diagnostics for FakeDiagnostics {
        fn started(&self) {
            self.record("started");
        }

        fn stopped(&self) {
            self.record("stopped");
        }

        fn paused(&self) {
            self.record("paused");
        }

        fn resumed(&self) {
            self.record("resumed");
        }

        fn trigger_registered(&self) {
            self.record("trigger registered");
        }

        fn trigger_registration_failed(&self, error: &str) {
            self.record(format!("trigger registration failed: {error}"));
        }

        fn trigger_succeeded(&self, outcome: TriggerOutcome) {
            self.record(format!(
                "trigger window={} original={:?} target={:?}",
                outcome.window, outcome.original, outcome.target
            ));
        }

        fn trigger_skipped(&self, window: Option<usize>, reason: &str) {
            self.record(format!("trigger skipped window={window:?}: {reason}"));
        }

        fn window_system_warning(&self, message: &str) {
            self.record(format!("X11 warning: {message}"));
        }

        fn window_system_error(&self, error: &str) {
            self.record(format!("X11 error: {error}"));
        }

        fn control_error(&self, error: &str) {
            self.record(format!("D-Bus error: {error}"));
        }

        fn tray_error(&self, error: &str) {
            self.record(format!("tray error: {error}"));
        }

        fn autostart_error(&self, error: &str) {
            self.record(format!("autostart error: {error}"));
        }
    }

    struct CapturedDiagnostics(std::sync::Arc<FakeDiagnostics>);

    impl Diagnostics for CapturedDiagnostics {
        fn started(&self) {
            self.0.started();
        }

        fn stopped(&self) {
            self.0.stopped();
        }

        fn paused(&self) {
            self.0.paused();
        }

        fn resumed(&self) {
            self.0.resumed();
        }

        fn trigger_registered(&self) {
            self.0.trigger_registered();
        }

        fn trigger_registration_failed(&self, error: &str) {
            self.0.trigger_registration_failed(error);
        }

        fn trigger_succeeded(&self, outcome: TriggerOutcome) {
            self.0.trigger_succeeded(outcome);
        }

        fn trigger_skipped(&self, window: Option<usize>, reason: &str) {
            self.0.trigger_skipped(window, reason);
        }

        fn window_system_warning(&self, message: &str) {
            self.0.window_system_warning(message);
        }

        fn window_system_error(&self, error: &str) {
            self.0.window_system_error(error);
        }

        fn control_error(&self, error: &str) {
            self.0.control_error(error);
        }

        fn tray_error(&self, error: &str) {
            self.0.tray_error(error);
        }

        fn autostart_error(&self, error: &str) {
            self.0.autostart_error(error);
        }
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
        snapshot: Option<CurrentWindow>,
        work_areas: Vec<Rect>,
        work_area_diagnostics: Vec<SystemDiagnostic>,
        work_area_error: bool,
        snapshots: RefCell<u32>,
        moves: RefCell<Vec<(usize, MoveTarget)>>,
    }

    impl FakeWindowSystem {
        fn new(snapshot: CurrentWindow) -> Self {
            Self {
                snapshot: Some(snapshot),
                work_areas: Vec::new(),
                work_area_diagnostics: Vec::new(),
                work_area_error: false,
                snapshots: RefCell::new(0),
                moves: RefCell::new(Vec::new()),
            }
        }
    }

    impl WindowSystem for FakeWindowSystem {
        fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError> {
            *self.snapshots.borrow_mut() += 1;
            Ok(self.snapshot.clone())
        }

        fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError> {
            if self.work_area_error {
                return Err(SystemError::WindowSystem(
                    "current work area unavailable".into(),
                ));
            }
            let candidates = self
                .work_areas
                .iter()
                .copied()
                .enumerate()
                .map(|(index, rect)| WorkAreaCandidate { index, rect })
                .collect::<Vec<_>>();
            Ok(WorkAreaSnapshot {
                candidates: if candidates.is_empty() {
                    vec![WorkAreaCandidate {
                        index: 0,
                        rect: Rect {
                            x: 0,
                            y: 0,
                            width: 100,
                            height: 100,
                        },
                    }]
                } else {
                    candidates
                },
                primary_index: None,
                source: crate::system::WorkAreaSource::NetCurrentDesktop,
                source_fallback: None,
                diagnostics: self.work_area_diagnostics.clone(),
            })
        }

        fn move_window_keep_size(
            &self,
            window: usize,
            target: MoveTarget,
        ) -> Result<(), SystemError> {
            self.moves.borrow_mut().push((window, target));
            Ok(())
        }
    }

    #[test]
    fn trigger_centers_outer_frame_and_keeps_original_client_size() {
        let fake = FakeWindowSystem {
            snapshot: Some(CurrentWindow {
                window: 42,
                eligibility: Eligibility::Eligible,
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
                frame_extents: FrameExtents {
                    left: 10,
                    right: 10,
                    top: 37,
                    bottom: 18,
                },
            }),
            work_areas: vec![Rect {
                x: 0,
                y: 0,
                width: 1000,
                height: 800,
            }],
            work_area_diagnostics: Vec::new(),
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
                work_area: WorkAreaSelection {
                    candidate: WorkAreaCandidate {
                        index: 0,
                        rect: Rect {
                            x: 0,
                            y: 0,
                            width: 1000,
                            height: 800,
                        },
                    },
                    fallback: None,
                },
                work_area_source: crate::system::WorkAreaSource::NetCurrentDesktop,
                work_area_source_fallback: None,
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
                    frame_extents: FrameExtents {
                        left: 10,
                        right: 10,
                        top: 37,
                        bottom: 18,
                    },
                }
            )]
        );
    }

    #[test]
    fn successful_trigger_records_window_original_and_target_coordinates() {
        let diagnostics = std::sync::Arc::new(FakeDiagnostics::default());
        let service = ApplicationService::with_diagnostics(
            FakeWindowSystem {
                snapshot: Some(CurrentWindow {
                    window: 42,
                    eligibility: Eligibility::Eligible,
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
                    frame_extents: FrameExtents::default(),
                }),
                work_areas: vec![Rect {
                    x: 0,
                    y: 0,
                    width: 1000,
                    height: 800,
                }],
                work_area_diagnostics: Vec::new(),
                work_area_error: false,
                snapshots: RefCell::new(0),
                moves: RefCell::new(Vec::new()),
            },
            FakeAutostart::disabled(),
            CapturedDiagnostics(std::sync::Arc::clone(&diagnostics)),
        );

        service.trigger().expect("trigger succeeds");

        let messages = diagnostics.messages();
        assert_eq!(
            messages,
            vec![
            "trigger window=42 original=Rect { x: 10, y: 3, width: 520, height: 355 } target=Rect { x: 240, y: 222, width: 520, height: 355 }"
                .to_owned()
            ]
        );
        let all = messages.join("\n");
        for forbidden in ["Window title", "Firefox", "private document", "keystrokes"] {
            assert!(
                !all.contains(forbidden),
                "forbidden diagnostic: {forbidden}"
            );
        }
    }

    #[test]
    fn a_failing_diagnostic_effect_does_not_block_centering() {
        let fake = FakeWindowSystem::new(CurrentWindow {
            window: 42,
            eligibility: Eligibility::Eligible,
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
            frame_extents: FrameExtents::default(),
        });
        let directory = std::env::temp_dir().join(format!(
            "wcenter-application-log-failure-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("create log failure fixture directory");
        let blocked_parent = directory.join("unavailable");
        std::fs::write(&blocked_parent, "not a directory").expect("block log directory");
        let service =
            ApplicationService::with_diagnostics(fake, FakeAutostart::disabled(), NoopDiagnostics);

        assert!(matches!(
            service.trigger().expect("logging failure is best effort"),
            Response::Centered(Some(TriggerOutcome { window: 42, .. }))
        ));
        assert_eq!(service.window_system.moves.borrow().len(), 1);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn work_area_fallbacks_are_recorded_through_the_diagnostic_port() {
        let diagnostics = std::sync::Arc::new(FakeDiagnostics::default());
        let fake = FakeWindowSystem::new(CurrentWindow {
            window: 42,
            eligibility: Eligibility::Eligible,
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
            frame_extents: FrameExtents::default(),
        });
        let mut fake = fake;
        fake.work_area_diagnostics = vec![
            crate::system::SystemDiagnostic::WorkAreaFallback(
                "_GTK_WORKAREAS_D0 unavailable; falling back to _NET_WORKAREA".into(),
            ),
            crate::system::SystemDiagnostic::PrimaryWorkAreaUnavailable(
                "RandR primary monitor unavailable".into(),
            ),
        ];
        let service = ApplicationService::with_diagnostics(
            fake,
            FakeAutostart::disabled(),
            CapturedDiagnostics(std::sync::Arc::clone(&diagnostics)),
        );

        service
            .trigger()
            .expect("fallback does not block centering");

        let messages = diagnostics.messages();
        assert!(
            messages
                .iter()
                .any(|message| { message.contains("X11 warning: _GTK_WORKAREAS_D0 unavailable") })
        );
        assert!(
            messages
                .iter()
                .any(|message| message.contains("X11 warning: RandR primary monitor unavailable"))
        );
        assert_eq!(service.window_system.moves.borrow().len(), 1);
    }

    #[test]
    fn autostart_failures_are_recorded_through_the_diagnostic_port() {
        let diagnostics = std::sync::Arc::new(FakeDiagnostics::default());
        let service = ApplicationService::with_diagnostics(
            FakeWindowSystem::new(CurrentWindow {
                window: 42,
                eligibility: Eligibility::Eligible,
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
                frame_extents: FrameExtents::default(),
            }),
            FakeAutostart::failing_enable(),
            CapturedDiagnostics(std::sync::Arc::clone(&diagnostics)),
        );

        assert!(
            service
                .request(Request::Autostart(AutostartRequest::On))
                .is_err()
        );
        let messages = diagnostics.messages();
        assert!(
            messages
                .iter()
                .any(|message| message.contains("autostart error: cannot write"))
        );
    }

    #[test]
    fn every_active_trigger_takes_a_fresh_current_window_snapshot() {
        let fake = FakeWindowSystem::new(CurrentWindow {
            window: 42,
            eligibility: Eligibility::Eligible,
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
            frame_extents: FrameExtents::default(),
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
                        frame_extents: FrameExtents::default(),
                    }
                ),
                (
                    42,
                    MoveTarget {
                        outer_x: 0,
                        outer_y: 25,
                        client_width: 100,
                        client_height: 50,
                        frame_extents: FrameExtents::default(),
                    }
                ),
            ]
        );
    }

    #[test]
    fn paused_trigger_does_not_take_a_snapshot_or_move_a_window() {
        let fake = FakeWindowSystem::new(CurrentWindow {
            window: 42,
            eligibility: Eligibility::Eligible,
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
            frame_extents: FrameExtents::default(),
        });
        let service = ApplicationService::new(fake, FakeAutostart::disabled());
        assert_eq!(service.pause(), Response::Paused);

        assert_eq!(
            service.trigger().expect("paused trigger is ignored"),
            Response::Skipped(TriggerSkip::Paused)
        );
        assert_eq!(*service.window_system.snapshots.borrow(), 0);
        assert!(service.window_system.moves.borrow().is_empty());
    }

    #[test]
    fn pause_and_resume_are_idempotent_without_touching_the_window_system() {
        let fake = FakeWindowSystem::new(CurrentWindow {
            window: 42,
            eligibility: Eligibility::Eligible,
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
            frame_extents: FrameExtents::default(),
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
            snapshot: Some(CurrentWindow {
                window: 42,
                eligibility: Eligibility::Eligible,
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
                frame_extents: FrameExtents::default(),
            }),
            work_areas: Vec::new(),
            work_area_diagnostics: Vec::new(),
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
        let fake = FakeWindowSystem::new(CurrentWindow {
            window: 42,
            eligibility: Eligibility::Ineligible(WindowSkipReason::Hidden),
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
            frame_extents: FrameExtents::default(),
        });
        let service = ApplicationService::new(fake, FakeAutostart::disabled());

        assert_eq!(
            service.trigger().expect("ineligible trigger is ignored"),
            Response::Skipped(TriggerSkip::IneligibleWindow {
                window: 42,
                reason: WindowSkipReason::Hidden,
            })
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
    fn centering_floors_negative_odd_offsets_toward_the_work_area_origin() {
        assert_eq!(
            center(
                Rect {
                    x: -1_600,
                    y: -200,
                    width: 1_600,
                    height: 900,
                },
                Rect {
                    x: 0,
                    y: 0,
                    width: 801,
                    height: 601,
                },
            ),
            Rect {
                x: -1_201,
                y: -51,
                width: 801,
                height: 601,
            }
        );
    }

    #[test]
    fn trigger_centers_in_the_work_area_with_the_largest_intersection() {
        let fake = FakeWindowSystem {
            snapshot: Some(CurrentWindow {
                window: 42,
                eligibility: Eligibility::Eligible,
                client_geometry: Rect {
                    x: 1_050,
                    y: 200,
                    width: 300,
                    height: 200,
                },
                outer_geometry: Rect {
                    x: 1_040,
                    y: 180,
                    width: 320,
                    height: 240,
                },
                frame_extents: FrameExtents {
                    left: 10,
                    right: 10,
                    top: 20,
                    bottom: 20,
                },
            }),
            work_areas: vec![
                Rect {
                    x: 0,
                    y: 0,
                    width: 1_000,
                    height: 800,
                },
                Rect {
                    x: 1_000,
                    y: 0,
                    width: 800,
                    height: 800,
                },
            ],
            work_area_diagnostics: Vec::new(),
            work_area_error: false,
            snapshots: RefCell::new(0),
            moves: RefCell::new(Vec::new()),
        };
        let service = ApplicationService::new(fake, FakeAutostart::disabled());

        assert_eq!(
            service.trigger().expect("trigger succeeds"),
            Response::Centered(Some(TriggerOutcome {
                window: 42,
                original: Rect {
                    x: 1_040,
                    y: 180,
                    width: 320,
                    height: 240,
                },
                target: Rect {
                    x: 1_240,
                    y: 280,
                    width: 320,
                    height: 240,
                },
                work_area: WorkAreaSelection {
                    candidate: WorkAreaCandidate {
                        index: 1,
                        rect: Rect {
                            x: 1_000,
                            y: 0,
                            width: 800,
                            height: 800,
                        },
                    },
                    fallback: None,
                },
                work_area_source: crate::system::WorkAreaSource::NetCurrentDesktop,
                work_area_source_fallback: None,
            }))
        );
    }

    #[test]
    fn tied_work_areas_use_a_logged_stable_fallback() {
        let snapshot = WorkAreaSnapshot {
            candidates: vec![
                WorkAreaCandidate {
                    index: 0,
                    rect: Rect {
                        x: 0,
                        y: 0,
                        width: 1_000,
                        height: 800,
                    },
                },
                WorkAreaCandidate {
                    index: 1,
                    rect: Rect {
                        x: 1_000,
                        y: 0,
                        width: 1_000,
                        height: 800,
                    },
                },
            ],
            primary_index: None,
            source: crate::system::WorkAreaSource::GtkPerDesktop,
            source_fallback: None,
            diagnostics: Vec::new(),
        };
        let outer = Rect {
            x: 900,
            y: 100,
            width: 200,
            height: 200,
        };

        assert_eq!(
            select_work_area(&snapshot, outer).expect("tie is selectable"),
            WorkAreaSelection {
                candidate: snapshot.candidates[0],
                fallback: Some(WorkAreaSelectionFallback::Tie),
            }
        );
    }

    #[test]
    fn primary_work_area_breaks_a_tie() {
        let snapshot = WorkAreaSnapshot {
            candidates: vec![
                WorkAreaCandidate {
                    index: 3,
                    rect: Rect {
                        x: 0,
                        y: 0,
                        width: 1_000,
                        height: 800,
                    },
                },
                WorkAreaCandidate {
                    index: 8,
                    rect: Rect {
                        x: 1_000,
                        y: 0,
                        width: 1_000,
                        height: 800,
                    },
                },
            ],
            primary_index: Some(8),
            source: crate::system::WorkAreaSource::GtkPerDesktop,
            source_fallback: None,
            diagnostics: Vec::new(),
        };
        let outer = Rect {
            x: 900,
            y: 100,
            width: 200,
            height: 200,
        };

        assert_eq!(
            select_work_area(&snapshot, outer).expect("primary breaks the tie"),
            WorkAreaSelection {
                candidate: snapshot.candidates[1],
                fallback: Some(WorkAreaSelectionFallback::Tie),
            }
        );
    }

    #[test]
    fn zero_intersection_is_diagnostic_and_prefers_the_primary_work_area() {
        let snapshot = WorkAreaSnapshot {
            candidates: vec![
                WorkAreaCandidate {
                    index: 2,
                    rect: Rect {
                        x: -2_000,
                        y: 0,
                        width: 1_000,
                        height: 800,
                    },
                },
                WorkAreaCandidate {
                    index: 5,
                    rect: Rect {
                        x: 1_000,
                        y: 0,
                        width: 1_000,
                        height: 800,
                    },
                },
            ],
            primary_index: Some(5),
            source: crate::system::WorkAreaSource::GtkPerDesktop,
            source_fallback: None,
            diagnostics: Vec::new(),
        };
        let outer = Rect {
            x: 300,
            y: 100,
            width: 200,
            height: 200,
        };

        assert_eq!(
            select_work_area(&snapshot, outer).expect("zero intersection falls back"),
            WorkAreaSelection {
                candidate: snapshot.candidates[1],
                fallback: Some(WorkAreaSelectionFallback::ZeroIntersection),
            }
        );
    }

    #[test]
    fn fallback_uses_the_lowest_candidate_index_not_input_vector_order() {
        let snapshot = WorkAreaSnapshot {
            candidates: vec![
                WorkAreaCandidate {
                    index: 7,
                    rect: Rect {
                        x: 100,
                        y: 0,
                        width: 100,
                        height: 100,
                    },
                },
                WorkAreaCandidate {
                    index: 2,
                    rect: Rect {
                        x: 300,
                        y: 0,
                        width: 100,
                        height: 100,
                    },
                },
            ],
            primary_index: None,
            source: crate::system::WorkAreaSource::GtkPerDesktop,
            source_fallback: None,
            diagnostics: Vec::new(),
        };

        assert_eq!(
            select_work_area(
                &snapshot,
                Rect {
                    x: 1_000,
                    y: 1_000,
                    width: 10,
                    height: 10,
                },
            )
            .expect("zero intersection falls back"),
            WorkAreaSelection {
                candidate: snapshot.candidates[1],
                fallback: Some(WorkAreaSelectionFallback::ZeroIntersection),
            }
        );
    }

    #[test]
    fn paused_and_no_current_window_triggers_are_diagnostic_skips() {
        struct NoCurrent;
        impl WindowSystem for NoCurrent {
            fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError> {
                Ok(None)
            }

            fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError> {
                Ok(WorkAreaSnapshot {
                    candidates: vec![],
                    primary_index: None,
                    source: crate::system::WorkAreaSource::NetCurrentDesktop,
                    source_fallback: None,
                    diagnostics: Vec::new(),
                })
            }

            fn move_window_keep_size(
                &self,
                _window: usize,
                _target: MoveTarget,
            ) -> Result<(), SystemError> {
                panic!("skipped Trigger must not move a window");
            }
        }

        let service = ApplicationService::new(NoCurrent, FakeAutostart::disabled());
        service.pause();
        assert_eq!(
            service.trigger().expect("paused Trigger is skipped"),
            Response::Skipped(TriggerSkip::Paused)
        );
        service.resume();
        assert_eq!(
            service.trigger().expect("no current window is skipped"),
            Response::Skipped(TriggerSkip::NoCurrentWindow)
        );
    }

    #[test]
    fn each_ineligible_window_reports_an_observable_skip_reason() {
        let reasons = [
            WindowSkipReason::SelfWindow,
            WindowSkipReason::NotInClientList,
            WindowSkipReason::NotMapped,
            WindowSkipReason::Hidden,
            WindowSkipReason::Minimized,
            WindowSkipReason::Maximized,
            WindowSkipReason::Cloaked,
            WindowSkipReason::EmptyGeometry,
            WindowSkipReason::Fullscreen,
            WindowSkipReason::Dialog,
            WindowSkipReason::Owned,
            WindowSkipReason::NoActivate,
            WindowSkipReason::ShellSurface,
            WindowSkipReason::DifferentSession,
            WindowSkipReason::PermissionRestricted,
            WindowSkipReason::Desktop,
            WindowSkipReason::Dock,
            WindowSkipReason::Toolbar,
            WindowSkipReason::Menu,
            WindowSkipReason::Utility,
            WindowSkipReason::Splash,
            WindowSkipReason::DropdownMenu,
            WindowSkipReason::PopupMenu,
            WindowSkipReason::Tooltip,
            WindowSkipReason::Notification,
            WindowSkipReason::Combo,
            WindowSkipReason::Dnd,
            WindowSkipReason::NonNormalType,
            WindowSkipReason::MoveNotAllowed,
        ];
        for reason in reasons {
            let service = ApplicationService::new(
                FakeWindowSystem::new(CurrentWindow {
                    window: 42,
                    eligibility: Eligibility::Ineligible(reason),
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
                    frame_extents: FrameExtents::default(),
                }),
                FakeAutostart::disabled(),
            );
            assert_eq!(
                service.trigger().expect("ineligible Trigger is skipped"),
                Response::Skipped(TriggerSkip::IneligibleWindow { window: 42, reason })
            );
            assert!(service.window_system.moves.borrow().is_empty());
            assert!(
                TriggerSkip::IneligibleWindow { window: 42, reason }
                    .diagnostic()
                    .contains(&format!("{reason:?}"))
            );
        }
    }

    #[test]
    fn status_reads_autostart_from_the_effect_port() {
        let service = ApplicationService::new(
            FakeWindowSystem::new(CurrentWindow {
                window: 42,
                eligibility: Eligibility::Eligible,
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
                frame_extents: FrameExtents::default(),
            }),
            FakeAutostart::enabled(),
        );

        assert_eq!(
            service.status().expect("status succeeds"),
            Response::Status {
                state: RunState::Active,
                autostart: true,
            }
        );
    }

    #[test]
    fn autostart_requests_create_read_remove_and_preserve_failure_state() {
        let service = ApplicationService::new(
            FakeWindowSystem::new(CurrentWindow {
                window: 42,
                eligibility: Eligibility::Eligible,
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
                frame_extents: FrameExtents::default(),
            }),
            FakeAutostart::disabled(),
        );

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

        let enabled = ApplicationService::new(
            FakeWindowSystem::new(CurrentWindow {
                window: 42,
                eligibility: Eligibility::Eligible,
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
                frame_extents: FrameExtents::default(),
            }),
            FakeAutostart::failing_disable(),
        );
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

        let disabled = ApplicationService::new(
            FakeWindowSystem::new(CurrentWindow {
                window: 42,
                eligibility: Eligibility::Eligible,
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
                frame_extents: FrameExtents::default(),
            }),
            FakeAutostart::failing_enable(),
        );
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
        let service = ApplicationService::new(
            FakeWindowSystem::new(CurrentWindow {
                window: 42,
                eligibility: Eligibility::Eligible,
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
                frame_extents: FrameExtents::default(),
            }),
            FakeAutostart::enabled(),
        );

        assert!(!service.shutdown().requested());
        assert_eq!(
            service.request(Request::Quit).expect("quit succeeds"),
            Response::Quit
        );
        assert!(service.shutdown().requested());
        assert_eq!(
            service
                .request(Request::Autostart(AutostartRequest::Status))
                .expect("autostart remains readable"),
            Response::Autostart(true)
        );
    }

    #[test]
    fn quit_uses_one_shared_shutdown_effect_for_every_caller() {
        let window_system = FakeWindowSystem::new(CurrentWindow {
            window: 42,
            eligibility: Eligibility::Eligible,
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
            frame_extents: FrameExtents::default(),
        });
        let diagnostics = Arc::new(FakeDiagnostics::default());
        let shutdown = Arc::new(ShutdownEffect::default());
        let service = ApplicationService::with_effects(
            window_system,
            FakeAutostart::disabled(),
            Arc::new(CapturedDiagnostics(Arc::clone(&diagnostics))),
            Arc::clone(&shutdown),
        );

        assert!(matches!(service.request(Request::Quit), Ok(Response::Quit)));
        assert!(shutdown.requested());
        assert!(service.shutdown().requested());
        assert_eq!(*service.window_system.snapshots.borrow(), 0);
        assert!(service.window_system.moves.borrow().is_empty());
    }
}
