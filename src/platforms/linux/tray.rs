//! Thin StatusNotifierItem adapter over the application service.
//!
//! GTK and AppIndicator integration lives behind a narrow backend so menu
//! behavior can be tested without a display or system tray host.

use crate::application::{ApplicationService, Request, Response, RunState};
use crate::platforms::linux::logging::{DiagnosticSink, Diagnostics};
use crate::system::WindowSystem;
use std::sync::Arc;

const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_INTERFACE: &str = "org.kde.StatusNotifierWatcher";

/// The complete, fixed tray menu. There are deliberately no additional rows.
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
    pub checked: Option<bool>,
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
                    checked: None,
                },
                MenuItem {
                    label: "Autostart",
                    action: MenuAction::ToggleAutostart,
                    checked: Some(autostart),
                },
                MenuItem {
                    label: "Quit",
                    action: MenuAction::Quit,
                    checked: None,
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

#[derive(Debug, thiserror::Error)]
pub enum TrayServiceError {
    #[error("{0}")]
    Service(#[from] crate::application::ServiceError),
    #[error("the application service returned an unexpected response")]
    UnexpectedServiceResponse,
}

pub fn dispatch<W>(
    service: &ApplicationService<W>,
    action: MenuAction,
) -> Result<MenuActionOutcome, TrayServiceError>
where
    W: WindowSystem,
{
    let response = match action {
        MenuAction::TogglePause => match service.state() {
            RunState::Active => service.request(Request::Pause)?,
            RunState::Paused => service.request(Request::Resume)?,
        },
        MenuAction::ToggleAutostart => match service.request(Request::Status)? {
            Response::Status { autostart, .. } => {
                service.request(Request::Autostart(if autostart {
                    crate::application::AutostartRequest::Off
                } else {
                    crate::application::AutostartRequest::On
                }))?
            }
            _ => return Err(TrayServiceError::UnexpectedServiceResponse),
        },
        MenuAction::Quit => service.request(Request::Quit)?,
    };
    Ok(match response {
        Response::Quit => MenuActionOutcome::QuitRequested,
        _ => MenuActionOutcome::Continue,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuActionOutcome {
    Continue,
    QuitRequested,
}

/// StatusNotifier host state at process startup. This is never re-armed after
/// initialization; a host that disappears remains absent until the next run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostState {
    Available,
    Missing,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StartupAction {
    Initialize,
    WarnAndContinue,
}

pub fn startup_action(host: HostState) -> StartupAction {
    match host {
        HostState::Available => StartupAction::Initialize,
        HostState::Missing => StartupAction::WarnAndContinue,
    }
}

/// A tray adapter that was initialized during this process start. Dropping it
/// removes the indicator; it is never recreated after host loss.
pub struct TrayRuntime<W>
where
    W: WindowSystem + Send + Sync + 'static,
{
    service: Arc<ApplicationService<W>>,
    diagnostics: Arc<dyn Diagnostics + Send + Sync>,
    // Keep the indicator alive while connected. `connection-changed(false)`
    // permanently removes it so it cannot reconnect to a later watcher.
    _indicator: std::rc::Rc<std::cell::RefCell<Option<appindicator3::Indicator>>>,
    _menu: gtk::Menu,
    pause: gtk::MenuItem,
    autostart: gtk::CheckMenuItem,
    _quit: gtk::MenuItem,
    syncing_autostart: std::rc::Rc<std::cell::Cell<bool>>,
    last_refresh: std::cell::Cell<std::time::Instant>,
}

impl<W> TrayRuntime<W>
where
    W: WindowSystem + Send + Sync + 'static,
{
    pub fn refresh(&self) {
        let callback_effects = TrayCallbackEffects::for_diagnostics(Arc::clone(&self.diagnostics));
        refresh_with_effects(self, &callback_effects);
        self.last_refresh.set(std::time::Instant::now());
    }

    pub fn pump(&self) {
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        if self.last_refresh.get().elapsed() >= std::time::Duration::from_secs(1) {
            self.refresh();
        }
    }
}

#[derive(Clone)]
struct TrayDiagnosticSink(Arc<dyn Diagnostics + Send + Sync>);

impl TrayDiagnosticSink {
    fn tray_error(&self, error: &str) {
        self.0.tray_error(error);
    }
}

#[derive(Clone)]
struct TrayCallbackEffects {
    diagnostics: TrayDiagnosticSink,
    stderr: DiagnosticSink,
}

impl TrayCallbackEffects {
    fn for_diagnostics(diagnostics: Arc<dyn Diagnostics + Send + Sync>) -> Self {
        Self {
            diagnostics: TrayDiagnosticSink(diagnostics),
            stderr: Arc::new(crate::platforms::linux::logging::stderr_diagnostic),
        }
    }

    fn error(&self, error: impl std::fmt::Display) {
        let message = format!("tray error: {error}");
        let logger = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.diagnostics.tray_error(&error.to_string());
        }));
        if logger.is_err() {
            (self.stderr)(&message);
        }
    }
}

fn update_autostart_with_effects<W>(
    service: &ApplicationService<W>,
    pause: &gtk::MenuItem,
    autostart: &gtk::CheckMenuItem,
    syncing: &std::cell::Cell<bool>,
    effects: &TrayCallbackEffects,
) where
    W: WindowSystem,
{
    if let Err(error) = dispatch(service, MenuAction::ToggleAutostart) {
        effects.error(&error);
    }
    sync_menu_item_with_effects(service, pause, autostart, syncing, effects);
}

fn sync_pause_label_with_effects<W>(
    service: &ApplicationService<W>,
    pause: &gtk::MenuItem,
    effects: &TrayCallbackEffects,
) where
    W: WindowSystem,
{
    use gtk::prelude::*;

    match MenuModel::from_service(service) {
        Ok(model) => pause.set_label(model.items[0].label),
        Err(error) => effects.error(&error),
    }
}

fn sync_menu_item_with_effects<W>(
    service: &ApplicationService<W>,
    pause: &gtk::MenuItem,
    autostart: &gtk::CheckMenuItem,
    syncing: &std::cell::Cell<bool>,
    effects: &TrayCallbackEffects,
) where
    W: WindowSystem,
{
    use gtk::prelude::*;

    match MenuModel::from_service(service) {
        Ok(model) => {
            pause.set_label(model.items[0].label);
            syncing.set(true);
            let checked = model.items[1].checked.unwrap_or(false);
            if autostart.is_active() == checked {
                autostart.set_inconsistent(false);
            } else {
                autostart.set_active(checked);
            }
            syncing.set(false);
        }
        Err(error) => effects.error(&error),
    }
}

fn refresh_with_effects<W>(runtime: &TrayRuntime<W>, effects: &TrayCallbackEffects)
where
    W: WindowSystem + Send + Sync + 'static,
{
    sync_menu_item_with_effects(
        &runtime.service,
        &runtime.pause,
        &runtime.autostart,
        &runtime.syncing_autostart,
        effects,
    );
}

#[derive(Debug, thiserror::Error)]
pub enum TrayError {
    #[error("GTK initialization failed: {0}")]
    Gtk(String),
}

pub fn initialize_with_host_state<W>(
    service: Arc<ApplicationService<W>>,
    diagnostics: Arc<dyn Diagnostics + Send + Sync>,
    host: HostState,
) -> Result<Option<TrayRuntime<W>>, TrayError>
where
    W: WindowSystem + Send + Sync + 'static,
{
    use appindicator3::prelude::*;
    use gtk::prelude::*;

    if startup_action(host) == StartupAction::WarnAndContinue {
        return Ok(None);
    }

    gtk::init().map_err(|error| TrayError::Gtk(error.to_string()))?;
    let callback_effects = TrayCallbackEffects::for_diagnostics(Arc::clone(&diagnostics));

    let menu = gtk::Menu::new();
    let pause = gtk::MenuItem::with_label("Pause");
    let autostart = gtk::CheckMenuItem::with_label("Autostart");
    let quit = gtk::MenuItem::with_label("Quit");
    menu.append(&pause);
    menu.append(&autostart);
    menu.append(&quit);
    menu.show_all();

    let syncing_autostart = std::rc::Rc::new(std::cell::Cell::new(false));
    {
        let service_pause = Arc::clone(&service);
        let diagnostics_pause = callback_effects.clone();
        let pause_item = pause.clone();
        pause.connect_activate(move |_| {
            if let Err(error) = dispatch(&service_pause, MenuAction::TogglePause) {
                diagnostics_pause.error(&error);
            }
            sync_pause_label_with_effects(&service_pause, &pause_item, &diagnostics_pause);
        });
        let service_autostart = Arc::clone(&service);
        let diagnostics_autostart = callback_effects.clone();
        let autostart_syncing = std::rc::Rc::clone(&syncing_autostart);
        let runtime_for_autostart = (pause.clone(), autostart.clone(), autostart_syncing.clone());
        autostart.connect_toggled(move |item| {
            if autostart_syncing.get() {
                gtk::glib::signal_stop_emission_by_name(item, "toggled");
                return;
            }
            let (pause, _, syncing) = &runtime_for_autostart;
            update_autostart_with_effects(
                &service_autostart,
                pause,
                item,
                syncing,
                &diagnostics_autostart,
            );
            gtk::glib::signal_stop_emission_by_name(item, "toggled");
        });
        let service_quit = Arc::clone(&service);
        let diagnostics_quit = callback_effects.clone();
        quit.connect_activate(move |_| match dispatch(&service_quit, MenuAction::Quit) {
            Ok(MenuActionOutcome::QuitRequested) => {}
            Ok(MenuActionOutcome::Continue) => {}
            Err(error) => {
                diagnostics_quit.error(&error);
            }
        });
    }

    let indicator = appindicator3::Indicator::new(
        "wcenter",
        "utilities-terminal",
        appindicator3::IndicatorCategory::ApplicationStatus,
    );
    indicator.set_title(Some("wcenter"));
    indicator.set_menu(Some(&menu));
    indicator.set_status(appindicator3::IndicatorStatus::Active);
    let indicator = std::rc::Rc::new(std::cell::RefCell::new(Some(indicator)));
    let had_connection = std::rc::Rc::new(std::cell::Cell::new(false));
    {
        let indicator_slot = std::rc::Rc::clone(&indicator);
        indicator
            .borrow()
            .as_ref()
            .expect("tray indicator is initialized")
            .connect_connection_changed(move |_, connected| {
                if connected {
                    had_connection.set(true);
                    return;
                }
                if !had_connection.get() {
                    return;
                }
                let indicator = {
                    let mut slot = indicator_slot.borrow_mut();
                    slot.take()
                };
                if let Some(indicator) = indicator {
                    indicator.set_status(appindicator3::IndicatorStatus::Passive);
                    drop(indicator);
                }
            });
    }
    indicator_app_ready();

    let runtime = TrayRuntime {
        service,
        diagnostics,
        _indicator: indicator,
        _menu: menu,
        pause,
        autostart,
        _quit: quit,
        syncing_autostart,
        last_refresh: std::cell::Cell::new(std::time::Instant::now()),
    };
    runtime.refresh();
    Ok(Some(runtime))
}

fn indicator_app_ready() {
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
}

pub fn probe_host_state() -> HostState {
    let available = crate::platforms::linux::control::call_control_on_bus(
        WATCHER_NAME,
        WATCHER_PATH,
        "org.freedesktop.DBus.Properties",
        "Get",
        &[
            WATCHER_INTERFACE.to_owned(),
            "IsStatusNotifierHostRegistered".to_owned(),
        ],
    );
    let Ok(available) = available else {
        return HostState::Missing;
    };
    let Ok((value,)): Result<(dbus::arg::Variant<bool>,), _> = available.read_all() else {
        return HostState::Missing;
    };
    if value.0 {
        HostState::Available
    } else {
        HostState::Missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::Rect;
    use crate::platforms::linux::autostart::{Autostart, AutostartError};
    use crate::system::{
        CurrentWindow, MoveTarget, SystemError, WorkAreaCandidate, WorkAreaSnapshot, WorkAreaSource,
    };

    struct NoopWindowSystem;
    struct FakeAutostart {
        enabled: std::sync::Mutex<bool>,
    }

    impl FakeAutostart {
        fn disabled() -> Self {
            Self {
                enabled: std::sync::Mutex::new(false),
            }
        }
    }

    impl Autostart for FakeAutostart {
        fn status(&self) -> Result<bool, AutostartError> {
            Ok(*self.enabled.lock().expect("fake autostart mutex poisoned"))
        }

        fn enable(&self) -> Result<(), AutostartError> {
            *self.enabled.lock().expect("fake autostart mutex poisoned") = true;
            Ok(())
        }

        fn disable(&self) -> Result<(), AutostartError> {
            *self.enabled.lock().expect("fake autostart mutex poisoned") = false;
            Ok(())
        }
    }

    impl WindowSystem for NoopWindowSystem {
        fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError> {
            Ok(None)
        }

        fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError> {
            Ok(WorkAreaSnapshot {
                candidates: vec![WorkAreaCandidate {
                    index: 0,
                    rect: Rect {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                    },
                }],
                primary_index: None,
                source: WorkAreaSource::NetCurrentDesktop,
                source_fallback: None,
                diagnostics: Vec::new(),
            })
        }

        fn move_window_keep_size(
            &self,
            _window: u32,
            _target: MoveTarget,
        ) -> Result<(), SystemError> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeDiagnostics {
        errors: std::sync::Mutex<Vec<String>>,
        panic_on_error: bool,
    }

    impl Diagnostics for FakeDiagnostics {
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
            if self.panic_on_error {
                panic!("fake diagnostics unavailable");
            }
            self.errors
                .lock()
                .expect("fake diagnostics mutex poisoned")
                .push(error.to_owned());
        }
        fn autostart_error(&self, _error: &str) {}
    }

    #[test]
    fn menu_contains_exactly_pause_autostart_and_quit() {
        assert_eq!(
            MenuModel::new(RunState::Active, false),
            MenuModel {
                items: vec![
                    MenuItem {
                        label: "Pause",
                        action: MenuAction::TogglePause,
                        checked: None,
                    },
                    MenuItem {
                        label: "Autostart",
                        action: MenuAction::ToggleAutostart,
                        checked: Some(false),
                    },
                    MenuItem {
                        label: "Quit",
                        action: MenuAction::Quit,
                        checked: None,
                    },
                ],
            }
        );
    }

    #[test]
    fn paused_menu_uses_resume_and_actual_autostart_state() {
        let model = MenuModel::new(RunState::Paused, true);

        assert_eq!(model.items.len(), 3);
        assert_eq!(model.items[0].label, "Resume");
        assert_eq!(model.items[1].label, "Autostart");
        assert_eq!(model.items[1].checked, Some(true));
        assert_eq!(model.items[2].label, "Quit");
    }

    #[test]
    fn pause_and_autostart_actions_delegate_to_the_application_service() {
        let service = ApplicationService::new(NoopWindowSystem, FakeAutostart::disabled());

        assert_eq!(
            dispatch(&service, MenuAction::TogglePause).expect("pause through tray"),
            MenuActionOutcome::Continue
        );
        assert_eq!(service.state(), RunState::Paused);
        assert_eq!(
            dispatch(&service, MenuAction::TogglePause).expect("resume through tray"),
            MenuActionOutcome::Continue
        );
        assert_eq!(service.state(), RunState::Active);

        assert_eq!(
            dispatch(&service, MenuAction::ToggleAutostart).expect("enable autostart"),
            MenuActionOutcome::Continue
        );
        assert_eq!(
            MenuModel::from_service(&service).expect("menu reads service state"),
            MenuModel::new(RunState::Active, true)
        );
    }

    #[test]
    fn quit_action_requests_quit_without_centering() {
        let service = ApplicationService::new(NoopWindowSystem, FakeAutostart::disabled());

        assert!(!service.shutdown().requested());
        assert_eq!(
            dispatch(&service, MenuAction::Quit).expect("quit through tray"),
            MenuActionOutcome::QuitRequested
        );
        assert!(service.shutdown().requested());
    }

    #[test]
    fn callback_errors_use_the_injected_diagnostic_port() {
        let diagnostics = Arc::new(FakeDiagnostics::default());
        let effects = TrayCallbackEffects::for_diagnostics(
            Arc::clone(&diagnostics) as Arc<dyn Diagnostics + Send + Sync>
        );

        effects.error("menu callback failed");

        assert_eq!(
            *diagnostics
                .errors
                .lock()
                .expect("fake diagnostics mutex poisoned"),
            vec!["menu callback failed"]
        );
    }

    #[test]
    fn tray_failures_use_the_shared_diagnostics_and_stderr_fallback() {
        let diagnostics = Arc::new(FakeDiagnostics::default());
        let fallback = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let fallback_messages = Arc::clone(&fallback);
        let effects = TrayCallbackEffects {
            diagnostics: TrayDiagnosticSink(
                Arc::clone(&diagnostics) as Arc<dyn Diagnostics + Send + Sync>
            ),
            stderr: Arc::new(move |message| {
                fallback_messages
                    .lock()
                    .expect("fallback mutex poisoned")
                    .push(message.to_owned());
            }),
        };

        effects.error("menu callback failed");

        assert_eq!(
            *diagnostics
                .errors
                .lock()
                .expect("fake diagnostics mutex poisoned"),
            vec!["menu callback failed"]
        );
        assert!(fallback.lock().expect("fallback mutex poisoned").is_empty());
    }

    #[test]
    fn tray_failure_logging_falls_back_to_stderr_when_the_diagnostic_port_panics() {
        let fallback = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let fallback_messages = Arc::clone(&fallback);
        let effects = TrayCallbackEffects {
            diagnostics: TrayDiagnosticSink(Arc::new(FakeDiagnostics {
                errors: std::sync::Mutex::new(Vec::new()),
                panic_on_error: true,
            })),
            stderr: Arc::new(move |message| {
                fallback_messages
                    .lock()
                    .expect("fallback mutex poisoned")
                    .push(message.to_owned());
            }),
        };

        effects.error("menu callback failed");

        assert_eq!(
            *fallback.lock().expect("fallback mutex poisoned"),
            vec!["tray error: menu callback failed"]
        );
    }

    #[test]
    fn missing_host_is_a_warning_and_does_not_block_core_startup() {
        assert_eq!(
            startup_action(HostState::Missing),
            StartupAction::WarnAndContinue
        );
        assert_eq!(
            startup_action(HostState::Available),
            StartupAction::Initialize
        );
    }
}
