//! Thin StatusNotifierItem adapter over the application service.
//!
//! GTK and AppIndicator integration lives behind a narrow backend so menu
//! behavior can be tested without a display or system tray host.

use crate::application::{ApplicationService, Request, Response, RunState};
use crate::system::WindowSystem;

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
    service: std::sync::Arc<ApplicationService<W>>,
    // Keep the indicator alive while connected. `connection-changed(false)`
    // permanently removes it so it cannot reconnect to a later watcher.
    _indicator: std::rc::Rc<std::cell::RefCell<Option<appindicator3::Indicator>>>,
    _menu: gtk::Menu,
    pause: gtk::MenuItem,
    autostart: gtk::CheckMenuItem,
    _quit: gtk::MenuItem,
    syncing_autostart: std::rc::Rc<std::cell::Cell<bool>>,
    last_refresh: std::cell::Cell<std::time::Instant>,
    quit_requested: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

pub struct TrayInitialization<W>
where
    W: WindowSystem + Send + Sync + 'static,
{
    runtime: Option<TrayRuntime<W>>,
}

impl<W> TrayInitialization<W>
where
    W: WindowSystem + Send + Sync + 'static,
{
    pub fn into_runtime(self) -> Option<TrayRuntime<W>> {
        self.runtime
    }
}

impl<W> TrayRuntime<W>
where
    W: WindowSystem + Send + Sync + 'static,
{
    pub fn refresh(&self) {
        if let Ok(model) = MenuModel::from_service(&self.service) {
            apply_menu_model(self, &model);
        }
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

    pub fn quit_requested(&self) -> bool {
        self.quit_requested
            .load(std::sync::atomic::Ordering::Acquire)
    }
}

fn apply_menu_model<W>(runtime: &TrayRuntime<W>, model: &MenuModel)
where
    W: WindowSystem + Send + Sync + 'static,
{
    use gtk::prelude::*;

    runtime.pause.set_label(model.items[0].label);
    runtime.syncing_autostart.set(true);
    let checked = model.items[1].checked.unwrap_or(false);
    if runtime.autostart.is_active() == checked {
        runtime.autostart.set_inconsistent(false);
    } else {
        runtime.autostart.set_active(checked);
    }
    runtime.syncing_autostart.set(false);
}

#[derive(Debug, thiserror::Error)]
pub enum TrayError {
    #[error("GTK initialization failed: {0}")]
    Gtk(String),
}

pub fn initialize<W>(
    service: std::sync::Arc<ApplicationService<W>>,
) -> Result<TrayInitialization<W>, TrayError>
where
    W: WindowSystem + Send + Sync + 'static,
{
    initialize_with_host_state(service, detect_host())
}

pub fn initialize_with_host_state<W>(
    service: std::sync::Arc<ApplicationService<W>>,
    host: HostState,
) -> Result<TrayInitialization<W>, TrayError>
where
    W: WindowSystem + Send + Sync + 'static,
{
    use appindicator3::prelude::*;
    use gtk::prelude::*;

    if startup_action(host) == StartupAction::WarnAndContinue {
        return Ok(TrayInitialization { runtime: None });
    }

    gtk::init().map_err(|error| TrayError::Gtk(error.to_string()))?;
    let quit_requested = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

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
        let service_pause = std::sync::Arc::clone(&service);
        let pause_item = pause.clone();
        pause.connect_activate(move |_| {
            if let Err(error) = dispatch(&service_pause, MenuAction::TogglePause) {
                crate::logging::diagnostic(&format!("tray pause/resume failed: {error}"));
            }
            if let Ok(model) = MenuModel::from_service(&service_pause) {
                pause_item.set_label(model.items[0].label);
            }
        });
        let service_autostart = std::sync::Arc::clone(&service);
        let autostart_syncing = std::rc::Rc::clone(&syncing_autostart);
        let runtime_for_autostart = (pause.clone(), autostart.clone(), autostart_syncing.clone());
        autostart.connect_toggled(move |item| {
            if autostart_syncing.get() {
                gtk::glib::signal_stop_emission_by_name(item, "toggled");
                return;
            }
            if let Err(error) = dispatch(&service_autostart, MenuAction::ToggleAutostart) {
                crate::logging::diagnostic(&format!("tray autostart failed: {error}"));
            }
            if let Ok(model) = MenuModel::from_service(&service_autostart) {
                let (pause, _, syncing) = &runtime_for_autostart;
                pause.set_label(model.items[0].label);
                syncing.set(true);
                let checked = model.items[1].checked.unwrap_or(false);
                if item.is_active() == checked {
                    item.set_inconsistent(false);
                } else {
                    item.set_active(checked);
                }
                gtk::glib::signal_stop_emission_by_name(item, "toggled");
                syncing.set(false);
            }
        });
        let service_quit = std::sync::Arc::clone(&service);
        let quit_requested_for_callback = std::sync::Arc::clone(&quit_requested);
        quit.connect_activate(move |_| match dispatch(&service_quit, MenuAction::Quit) {
            Ok(MenuActionOutcome::QuitRequested) => {
                quit_requested_for_callback.store(true, std::sync::atomic::Ordering::Release);
            }
            Ok(MenuActionOutcome::Continue) => {}
            Err(error) => {
                crate::logging::diagnostic(&format!("tray quit failed: {error}"));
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
        _indicator: indicator,
        _menu: menu,
        pause,
        autostart,
        _quit: quit,
        syncing_autostart,
        last_refresh: std::cell::Cell::new(std::time::Instant::now()),
        quit_requested,
    };
    runtime.refresh();
    Ok(TrayInitialization {
        runtime: Some(runtime),
    })
}

fn indicator_app_ready() {
    while gtk::events_pending() {
        gtk::main_iteration_do(false);
    }
}

fn detect_host() -> HostState {
    let available = crate::control::call_control_on_bus(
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

pub fn probe_host_state() -> HostState {
    detect_host()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::Rect;
    use crate::autostart::{Autostart, AutostartError};
    use crate::system::{
        ActiveWindow, MoveTarget, SystemError, WorkAreaCandidate, WorkAreaSnapshot, WorkAreaSource,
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
        fn snapshot_active_window(&self) -> Result<Option<ActiveWindow>, SystemError> {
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

        assert_eq!(
            dispatch(&service, MenuAction::Quit).expect("quit through tray"),
            MenuActionOutcome::QuitRequested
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
