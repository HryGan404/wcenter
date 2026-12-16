//! X11 and EWMH platform adapter.

use std::collections::HashSet;
use std::sync::Mutex;

use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::Event;
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageData, ClientMessageEvent, ConnectionExt as _, EventMask, GrabMode,
    Keycode, MapState, ModMask, Window,
};
use x11rb::rust_connection::RustConnection;

use crate::application::Rect;
use crate::system::{
    CurrentWindow, Eligibility, FrameExtents, MoveTarget, SkipReason, SystemDiagnostic,
    SystemError, WindowSystem, WorkAreaCandidate, WorkAreaSnapshot, WorkAreaSource,
    WorkAreaSourceFallback,
};

const NET_ACTIVE_WINDOW: &str = "_NET_ACTIVE_WINDOW";
const NET_WORKAREA: &str = "_NET_WORKAREA";
const NET_MOVERESIZE_WINDOW: &str = "_NET_MOVERESIZE_WINDOW";
const NET_CLIENT_LIST: &str = "_NET_CLIENT_LIST";
const NET_WM_WINDOW_TYPE: &str = "_NET_WM_WINDOW_TYPE";
const NET_WM_WINDOW_TYPE_NORMAL: &str = "_NET_WM_WINDOW_TYPE_NORMAL";
const NET_WM_WINDOW_TYPE_DIALOG: &str = "_NET_WM_WINDOW_TYPE_DIALOG";
const NET_WM_STATE: &str = "_NET_WM_STATE";
const NET_WM_STATE_HIDDEN: &str = "_NET_WM_STATE_HIDDEN";
const NET_WM_STATE_MAXIMIZED_HORZ: &str = "_NET_WM_STATE_MAXIMIZED_HORZ";
const NET_WM_STATE_MAXIMIZED_VERT: &str = "_NET_WM_STATE_MAXIMIZED_VERT";
const NET_WM_STATE_FULLSCREEN: &str = "_NET_WM_STATE_FULLSCREEN";
const NET_WM_ALLOWED_ACTIONS: &str = "_NET_WM_ALLOWED_ACTIONS";
const NET_WM_ACTION_MOVE: &str = "_NET_WM_ACTION_MOVE";
const NET_FRAME_EXTENTS: &str = "_NET_FRAME_EXTENTS";
const GTK_FRAME_EXTENTS: &str = "_GTK_FRAME_EXTENTS";
const NET_CURRENT_DESKTOP: &str = "_NET_CURRENT_DESKTOP";
const NET_NUMBER_OF_DESKTOPS: &str = "_NET_NUMBER_OF_DESKTOPS";
const WM_TRANSIENT_FOR: &str = "WM_TRANSIENT_FOR";
const CTRL_ALT_BITS: u16 = (1u16 << 2) | (1u16 << 3);

#[derive(Debug, thiserror::Error)]
pub enum X11Error {
    #[error("cannot connect to X11 DISPLAY: {0}")]
    Connect(#[from] x11rb::errors::ConnectError),
    #[error("X11 request failed: {0}")]
    Request(#[from] x11rb::errors::ReplyOrIdError),
    #[error("X11 reply failed: {0}")]
    Reply(#[from] x11rb::errors::ReplyError),
    #[error("X11 connection failed: {0}")]
    Connection(#[from] x11rb::errors::ConnectionError),
    #[error("required EWMH support is missing: {0}")]
    MissingCapability(&'static str),
    #[error("required EWMH property is invalid: {0}")]
    InvalidCapability(&'static str),
    #[error("failed to register Ctrl+Alt+C (the shortcut may already be in use)")]
    TriggerConflict,
    #[error("X11 operation failed: {0}")]
    Operation(String),
}

impl From<X11Error> for SystemError {
    fn from(value: X11Error) -> Self {
        SystemError::WindowSystem(value.to_string())
    }
}

pub struct X11WindowSystem {
    connection: RustConnection,
    root: Window,
    atoms: Atoms,
    trigger_keycode: Keycode,
    grabbed_keys: Mutex<Vec<(Keycode, ModMask)>>,
}

impl Drop for X11WindowSystem {
    fn drop(&mut self) {
        self.ungrab_trigger();
    }
}

#[derive(Clone, Copy)]
struct Atoms {
    current_window: Atom,
    workarea: Atom,
    move_resize_window: Atom,
    client_list: Atom,
    window_type: Atom,
    normal: Atom,
    kde_override: Atom,
    dialog: Atom,
    desktop: Atom,
    dock: Atom,
    toolbar: Atom,
    menu: Atom,
    utility: Atom,
    splash: Atom,
    dropdown_menu: Atom,
    popup_menu: Atom,
    tooltip: Atom,
    notification: Atom,
    combo: Atom,
    dnd: Atom,
    state: Atom,
    hidden: Atom,
    maximized_horz: Atom,
    maximized_vert: Atom,
    fullscreen: Atom,
    allowed_actions: Atom,
    move_action: Atom,
    net_frame_extents: Atom,
    gtk_frame_extents: Atom,
    current_desktop: Atom,
    number_of_desktops: Atom,
    transient_for: Atom,
}

impl X11WindowSystem {
    pub fn connect_and_grab() -> Result<Self, X11Error> {
        let (connection, screen_number) = x11rb::connect(None)?;
        let root = connection.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&connection)?;
        atoms.verify_mandatory(&connection, root)?;
        let trigger_keycode = keycode_for_c(&connection)?;
        let system = Self {
            connection,
            root,
            atoms,
            trigger_keycode,
            grabbed_keys: Mutex::new(Vec::new()),
        };
        system.grab_trigger()?;
        Ok(system)
    }

    pub fn grab_trigger(&self) -> Result<(), X11Error> {
        self.grab_trigger_with_keycode(self.trigger_keycode)
    }

    fn grab_trigger_with_keycode(&self, keycode: Keycode) -> Result<(), X11Error> {
        let variants = trigger_modifiers();
        let mut cookies = Vec::with_capacity(variants.len());
        for modifiers in variants {
            cookies.push(self.connection.grab_key(
                true,
                self.root,
                modifiers,
                keycode,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )?);
        }
        // XGrabKey reports BadAccess asynchronously. Check each request before
        // the process can claim to be ready; a generic sync can consume an
        // unrelated queued event first.
        for cookie in cookies {
            let Err(error) = cookie.check() else {
                continue;
            };
            return Err(classify_grab_error(&error));
        }
        self.connection
            .get_input_focus()?
            .reply()
            .map_err(|error| classify_grab_error(&error))?;
        *self
            .grabbed_keys
            .lock()
            .expect("grabbed key mutex poisoned") =
            variants.into_iter().map(|mask| (keycode, mask)).collect();
        Ok(())
    }

    pub fn ungrab_trigger(&self) {
        let keys = self
            .grabbed_keys
            .lock()
            .expect("grabbed key mutex poisoned");
        if keys.is_empty() {
            return;
        }
        for (keycode, modifiers) in keys.iter().copied() {
            if let Ok(cookie) = self.connection.ungrab_key(keycode, self.root, modifiers) {
                let _ = cookie.check();
            }
        }
        let _ = self.connection.flush();
    }

    pub fn trigger_key_press(&self, event: &Event) -> Result<bool, X11Error> {
        let Event::KeyPress(event) = event else {
            return Ok(false);
        };
        let masks = trigger_modifier_masks();
        let state = u16::from(event.state);
        let trigger = event.detail == self.trigger_keycode && masks.contains(&state);
        if trigger {
            // ADR-0003 keeps replay disabled: an independent two-process probe
            // observed no forwarded Trigger and a stuck modifier sequence.
            self.connection
                .allow_events(x11rb::protocol::xproto::Allow::ASYNC_KEYBOARD, event.time)
                .map_err(X11Error::from)?
                .check()
                .map_err(X11Error::from)?;
        }
        Ok(trigger)
    }

    pub fn connection(&self) -> &RustConnection {
        &self.connection
    }

    fn read_optional_property_u32(
        &self,
        window: Window,
        property: Atom,
    ) -> Result<Vec<u32>, X11Error> {
        let reply = self
            .connection
            .get_property(false, window, property, AtomEnum::ANY, 0, u32::MAX)?
            .reply()?;
        if reply.type_ == AtomEnum::NONE.into() {
            return Ok(Vec::new());
        }
        self.decode_optional_property_u32(&reply)
    }

    fn decode_optional_property_u32(
        &self,
        reply: &x11rb::protocol::xproto::GetPropertyReply,
    ) -> Result<Vec<u32>, X11Error> {
        if reply.type_ == AtomEnum::NONE.into() {
            return Ok(Vec::new());
        }
        decode_property_u32(reply, AtomEnum::ANY.into())
    }

    fn read_nonempty_property_u32_as(
        &self,
        window: Window,
        property: Atom,
        expected_type: Atom,
    ) -> Result<Vec<u32>, X11Error> {
        let reply = self
            .connection
            .get_property(false, window, property, AtomEnum::ANY, 0, u32::MAX)?
            .reply()?;
        if reply.type_ == AtomEnum::NONE.into() {
            return Err(X11Error::Operation("X11 property is missing".into()));
        }
        decode_property_u32(&reply, expected_type)
    }

    fn read_gtk_work_area(&self, desktop: u32) -> Result<Option<Vec<u32>>, X11Error> {
        let atom = intern(&self.connection, &gtk_workarea_property_name(desktop))?;
        let reply = self
            .connection
            .get_property(false, self.root, atom, AtomEnum::CARDINAL, 0, u32::MAX)?
            .reply()?;
        if reply.type_ == AtomEnum::NONE.into() {
            return Ok(None);
        }
        decode_property_u32(&reply, AtomEnum::CARDINAL.into()).map(Some)
    }

    fn current_window_id(&self) -> Result<Option<Window>, X11Error> {
        let id = self
            .read_optional_property_u32(self.root, self.atoms.current_window)?
            .first()
            .copied()
            .unwrap_or(0);
        Ok((id != 0).then_some(id))
    }

    fn randr_primary_monitor(&self) -> Result<Option<MonitorGeometry>, X11Error> {
        let Some(_) = self
            .connection
            .extension_information(randr::X11_EXTENSION_NAME)?
        else {
            return Ok(None);
        };
        let version = self
            .connection
            .randr_query_version(1, 5)?
            .reply()
            .map_err(|error| X11Error::Operation(format!("RandR version query failed: {error}")))?;
        if version.major_version < 1 || (version.major_version == 1 && version.minor_version < 5) {
            return Ok(None);
        }
        let reply = self
            .connection
            .randr_get_monitors(self.root, true)?
            .reply()
            .map_err(|error| X11Error::Operation(format!("RandR monitor query failed: {error}")))?;
        let mut primaries = reply.monitors.into_iter().filter(|monitor| monitor.primary);
        let Some(primary) = primaries.next() else {
            return Ok(None);
        };
        if primaries.next().is_some() {
            return Ok(None);
        }
        let width = u32::from(primary.width);
        let height = u32::from(primary.height);
        if width == 0 || height == 0 {
            return Ok(None);
        }
        Ok(Some(MonitorGeometry {
            primary: true,
            rect: Rect {
                x: i32::from(primary.x),
                y: i32::from(primary.y),
                width,
                height,
            },
        }))
    }

    fn client_list_contains(&self, window: Window) -> Result<bool, X11Error> {
        let reply = self
            .connection
            .get_property(
                false,
                self.root,
                self.atoms.client_list,
                AtomEnum::ANY,
                0,
                u32::MAX,
            )?
            .reply()?;
        if reply.type_ == AtomEnum::NONE.into() {
            return Ok(false);
        }
        Ok(self.decode_optional_property_u32(&reply)?.contains(&window))
    }

    fn owns_window(&self, window: Window) -> bool {
        let setup = self.connection.setup();
        let end = setup
            .resource_id_base
            .saturating_add(setup.resource_id_mask.saturating_add(1));
        window >= setup.resource_id_base && window < end
    }

    fn is_mapped(&self, window: Window) -> Result<bool, X11Error> {
        self.connection
            .get_window_attributes(window)
            .map_err(X11Error::from)?
            .reply()
            .map(|reply| reply.map_state == MapState::VIEWABLE)
            .map_err(X11Error::from)
    }

    fn has_atom(&self, window: Window, property: Atom, required: Atom) -> Result<bool, X11Error> {
        Ok(self
            .read_optional_property_u32(window, property)?
            .contains(&required))
    }

    fn is_window_transient(&self, window: Window) -> Result<bool, X11Error> {
        Ok(self
            .read_optional_property_u32(window, self.atoms.transient_for)?
            .first()
            .copied()
            .is_some_and(|transient_for| transient_for != 0))
    }

    fn client_geometry(&self, window: Window) -> Result<Rect, X11Error> {
        let geometry = self.connection.get_geometry(window)?.reply()?;
        let translated = self
            .connection
            .translate_coordinates(window, self.root, 0, 0)?
            .reply()?;
        Ok(Rect {
            x: i32::from(translated.dst_x),
            y: i32::from(translated.dst_y),
            width: u32::from(geometry.width),
            height: u32::from(geometry.height),
        })
    }

    fn frame_extents(&self, window: Window) -> Result<FrameExtents, X11Error> {
        let net = self.read_optional_property_u32(window, self.atoms.net_frame_extents)?;
        let gtk = self.read_optional_property_u32(window, self.atoms.gtk_frame_extents)?;
        Ok(frame_extents(&net, &gtk))
    }

    fn window_geometry(&self, window: Window) -> Result<(Rect, FrameExtents, Rect), X11Error> {
        let client = self.client_geometry(window)?;
        let extents = self.frame_extents(window)?;
        Ok((client, extents, outer_geometry(client, extents)))
    }

    fn read_window_snapshot(&self, window: Window) -> Result<Option<CurrentWindow>, X11Error> {
        let eligibility = self.eligibility(window)?;
        let (client, frame_extents, outer) = self.window_geometry(window)?;
        Ok(Some(CurrentWindow {
            window: window as usize,
            eligibility,
            client_geometry: client,
            outer_geometry: outer,
            frame_extents,
        }))
    }

    fn eligibility(&self, window: Window) -> Result<Eligibility, X11Error> {
        let managed = self.client_list_contains(window)?;
        if !managed {
            return Ok(Eligibility::Ineligible(SkipReason::NotInClientList));
        }
        if !self.is_mapped(window)? {
            return Ok(Eligibility::Ineligible(SkipReason::NotMapped));
        }
        if self.has_atom(window, self.atoms.state, self.atoms.hidden)? {
            return Ok(Eligibility::Ineligible(SkipReason::Hidden));
        }
        let states = self.read_optional_property_u32(window, self.atoms.state)?;
        if let Some(reason) = prohibited_state(
            &states,
            self.atoms.maximized_horz,
            self.atoms.maximized_vert,
            self.atoms.fullscreen,
        ) {
            return Ok(Eligibility::Ineligible(reason));
        }
        let types = self.read_optional_property_u32(window, self.atoms.window_type)?;
        let types = effective_window_types(
            &types,
            managed,
            self.is_window_transient(window)?,
            self.atoms.dialog,
        );
        let compatibility_types = [self.atoms.kde_override];
        if let Some(reason) = window_type_skip_reason(
            &types,
            self.atoms.normal,
            &compatibility_types,
            &self.atoms.special_window_types(),
        ) {
            return Ok(Eligibility::Ineligible(reason));
        }
        if !self.has_atom(window, self.atoms.allowed_actions, self.atoms.move_action)? {
            return Ok(Eligibility::Ineligible(SkipReason::MoveNotAllowed));
        }
        Ok(Eligibility::Eligible)
    }
}

impl WindowSystem for X11WindowSystem {
    fn snapshot_current_window(&self) -> Result<Option<CurrentWindow>, SystemError> {
        let Some(window) = self.current_window_id()? else {
            return Ok(None);
        };
        if self.owns_window(window) {
            return Ok(Some(CurrentWindow {
                window: window as usize,
                eligibility: Eligibility::Ineligible(SkipReason::SelfWindow),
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
        self.read_window_snapshot(window).map_err(SystemError::from)
    }

    fn work_areas(&self) -> Result<WorkAreaSnapshot, SystemError> {
        self.work_areas_for_current_desktop()
            .map_err(SystemError::from)
    }

    fn move_window_keep_size(&self, window: usize, target: MoveTarget) -> Result<(), SystemError> {
        let window = Window::try_from(window)
            .map_err(|_| SystemError::WindowSystem("invalid X11 window ID".into()))?;
        let event = move_resize_event(window, self.atoms.move_resize_window, target);
        self.connection
            .send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )
            .map_err(X11Error::from)?
            .check()
            .map_err(X11Error::from)
            .map_err(SystemError::from)
    }
}

impl X11WindowSystem {
    fn work_areas_for_current_desktop(&self) -> Result<WorkAreaSnapshot, X11Error> {
        let desktop_values = self.read_nonempty_property_u32_as(
            self.root,
            self.atoms.current_desktop,
            AtomEnum::CARDINAL.into(),
        )?;
        let desktop_count_values = self.read_nonempty_property_u32_as(
            self.root,
            self.atoms.number_of_desktops,
            AtomEnum::CARDINAL.into(),
        )?;
        let desktop =
            current_desktop_from_values(desktop_values.first(), desktop_count_values.first())
                .map_err(X11Error::Operation)?;

        // The probe established _GTK_WORKAREAS_D<n>: CARDINAL[4] x,y,w,h.
        // Do not parse the bare _GTK_WORKAREAS property or infer another layout.
        let gtk_values = self.read_gtk_work_area(desktop);
        let mut diagnostics = Vec::new();
        let (gtk_property_exists, gtk_values, gtk_read_error) = match gtk_values {
            Ok(Some(values)) => (true, values, None),
            Ok(None) => (false, Vec::new(), None),
            Err(error) => {
                diagnostics.push(SystemDiagnostic::WorkAreaFallback(format!(
                    "_GTK_WORKAREAS_D{desktop} unavailable; falling back to _NET_WORKAREA: {error}"
                )));
                (false, Vec::new(), Some(error))
            }
        };
        if gtk_property_exists && parse_gtk_work_areas(&gtk_values).is_none() {
            diagnostics.push(SystemDiagnostic::WorkAreaFallback(format!(
                "_GTK_WORKAREAS_D{desktop} has an invalid layout; falling back to _NET_WORKAREA"
            )));
        }
        match choose_work_area_source(&gtk_values, gtk_property_exists, gtk_read_error.is_some()) {
            WorkAreaSourceChoice::Gtk(candidates) => {
                let (primary_index, primary_diagnostic) = self.primary_candidate_index(&candidates);
                if let Some(message) = primary_diagnostic {
                    diagnostics.push(SystemDiagnostic::PrimaryWorkAreaUnavailable(message));
                }
                Ok(WorkAreaSnapshot {
                    primary_index,
                    candidates,
                    source: WorkAreaSource::GtkPerDesktop,
                    source_fallback: None,
                    diagnostics,
                })
            }
            WorkAreaSourceChoice::Net(source_fallback) => {
                let values = self.read_nonempty_property_u32_as(
                    self.root,
                    self.atoms.workarea,
                    AtomEnum::CARDINAL.into(),
                )?;
                let area = net_work_area(&values, desktop).map_err(X11Error::Operation)?;
                let candidates = vec![WorkAreaCandidate {
                    index: 0,
                    rect: area,
                }];
                let (primary_index, primary_diagnostic) = self.primary_candidate_index(&candidates);
                if let Some(message) = primary_diagnostic {
                    diagnostics.push(SystemDiagnostic::PrimaryWorkAreaUnavailable(message));
                }
                Ok(WorkAreaSnapshot {
                    candidates,
                    primary_index,
                    source: WorkAreaSource::NetCurrentDesktop,
                    source_fallback: Some(source_fallback),
                    diagnostics,
                })
            }
        }
    }

    fn primary_candidate_index(
        &self,
        candidates: &[WorkAreaCandidate],
    ) -> (Option<usize>, Option<String>) {
        match self.randr_primary_monitor() {
            Ok(Some(primary)) => (primary_candidate_index(candidates, &[primary]), None),
            Ok(None) => (None, None),
            Err(error) => (
                None,
                Some(format!(
                    "RandR primary monitor unavailable; leaving primary Work area unknown: {error}"
                )),
            ),
        }
    }
}

impl Atoms {
    fn special_window_types(&self) -> [(Atom, SkipReason); 13] {
        [
            (self.desktop, SkipReason::Desktop),
            (self.dock, SkipReason::Dock),
            (self.toolbar, SkipReason::Toolbar),
            (self.menu, SkipReason::Menu),
            (self.utility, SkipReason::Utility),
            (self.splash, SkipReason::Splash),
            (self.dialog, SkipReason::Dialog),
            (self.dropdown_menu, SkipReason::DropdownMenu),
            (self.popup_menu, SkipReason::PopupMenu),
            (self.tooltip, SkipReason::Tooltip),
            (self.notification, SkipReason::Notification),
            (self.combo, SkipReason::Combo),
            (self.dnd, SkipReason::Dnd),
        ]
    }

    fn intern(connection: &RustConnection) -> Result<Self, X11Error> {
        Ok(Self {
            current_window: intern(connection, NET_ACTIVE_WINDOW)?,
            workarea: intern(connection, NET_WORKAREA)?,
            move_resize_window: intern(connection, NET_MOVERESIZE_WINDOW)?,
            client_list: intern(connection, NET_CLIENT_LIST)?,
            window_type: intern(connection, NET_WM_WINDOW_TYPE)?,
            normal: intern(connection, NET_WM_WINDOW_TYPE_NORMAL)?,
            kde_override: intern(connection, "_KDE_NET_WM_WINDOW_TYPE_OVERRIDE")?,
            dialog: intern(connection, NET_WM_WINDOW_TYPE_DIALOG)?,
            desktop: intern(connection, "_NET_WM_WINDOW_TYPE_DESKTOP")?,
            dock: intern(connection, "_NET_WM_WINDOW_TYPE_DOCK")?,
            toolbar: intern(connection, "_NET_WM_WINDOW_TYPE_TOOLBAR")?,
            menu: intern(connection, "_NET_WM_WINDOW_TYPE_MENU")?,
            utility: intern(connection, "_NET_WM_WINDOW_TYPE_UTILITY")?,
            splash: intern(connection, "_NET_WM_WINDOW_TYPE_SPLASH")?,
            dropdown_menu: intern(connection, "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU")?,
            popup_menu: intern(connection, "_NET_WM_WINDOW_TYPE_POPUP_MENU")?,
            tooltip: intern(connection, "_NET_WM_WINDOW_TYPE_TOOLTIP")?,
            notification: intern(connection, "_NET_WM_WINDOW_TYPE_NOTIFICATION")?,
            combo: intern(connection, "_NET_WM_WINDOW_TYPE_COMBO")?,
            dnd: intern(connection, "_NET_WM_WINDOW_TYPE_DND")?,
            state: intern(connection, NET_WM_STATE)?,
            hidden: intern(connection, NET_WM_STATE_HIDDEN)?,
            maximized_horz: intern(connection, NET_WM_STATE_MAXIMIZED_HORZ)?,
            maximized_vert: intern(connection, NET_WM_STATE_MAXIMIZED_VERT)?,
            fullscreen: intern(connection, NET_WM_STATE_FULLSCREEN)?,
            allowed_actions: intern(connection, NET_WM_ALLOWED_ACTIONS)?,
            move_action: intern(connection, NET_WM_ACTION_MOVE)?,
            net_frame_extents: intern(connection, NET_FRAME_EXTENTS)?,
            gtk_frame_extents: intern(connection, GTK_FRAME_EXTENTS)?,
            current_desktop: intern(connection, NET_CURRENT_DESKTOP)?,
            number_of_desktops: intern(connection, NET_NUMBER_OF_DESKTOPS)?,
            transient_for: intern(connection, WM_TRANSIENT_FOR)?,
        })
    }

    fn verify_mandatory(&self, connection: &RustConnection, root: Window) -> Result<(), X11Error> {
        let supported_atom = intern(connection, "_NET_SUPPORTED")?;
        let reply = connection
            .get_property(false, root, supported_atom, AtomEnum::ATOM, 0, u32::MAX)?
            .reply()?;
        let supported = decode_property_u32(&reply, AtomEnum::ATOM.into())
            .map_err(|_| X11Error::InvalidCapability("_NET_SUPPORTED"))?;
        let supported: HashSet<u32> = supported.into_iter().collect();
        for (atom, name) in [
            (self.current_window, NET_ACTIVE_WINDOW),
            (self.workarea, NET_WORKAREA),
            (self.move_resize_window, NET_MOVERESIZE_WINDOW),
        ] {
            if !supported.contains(&atom) {
                return Err(X11Error::MissingCapability(name));
            }
        }

        let active_reply = connection
            .get_property(
                false,
                root,
                self.current_window,
                AtomEnum::WINDOW,
                0,
                u32::MAX,
            )?
            .reply()?;
        validate_required_property(
            &active_reply,
            AtomEnum::WINDOW.into(),
            NET_ACTIVE_WINDOW,
            |values| values.len() == 1,
        )?;

        let workarea_reply = connection
            .get_property(false, root, self.workarea, AtomEnum::CARDINAL, 0, u32::MAX)?
            .reply()?;
        validate_required_property(
            &workarea_reply,
            AtomEnum::CARDINAL.into(),
            NET_WORKAREA,
            |values| values.len() >= 4 && values.len() % 4 == 0,
        )?;
        Ok(())
    }
}

fn validate_required_property(
    reply: &x11rb::protocol::xproto::GetPropertyReply,
    expected_type: Atom,
    name: &'static str,
    valid_length: impl FnOnce(&[u32]) -> bool,
) -> Result<(), X11Error> {
    if reply.type_ == AtomEnum::NONE.into() {
        return Err(X11Error::MissingCapability(name));
    }
    let values =
        decode_property_u32(reply, expected_type).map_err(|_| X11Error::InvalidCapability(name))?;
    if !valid_length(&values) {
        return Err(X11Error::InvalidCapability(name));
    }
    Ok(())
}

fn intern(connection: &RustConnection, name: &str) -> Result<Atom, X11Error> {
    Ok(connection
        .intern_atom(false, name.as_bytes())?
        .reply()?
        .atom)
}

pub fn trigger_modifiers() -> [ModMask; 4] {
    [
        ModMask::from(CTRL_ALT_BITS),
        ModMask::from(CTRL_ALT_BITS | (1u16 << 1)),
        ModMask::from(CTRL_ALT_BITS | (1u16 << 4)),
        ModMask::from(CTRL_ALT_BITS | (1u16 << 1) | (1u16 << 4)),
    ]
}

fn keycode_for_c(connection: &RustConnection) -> Result<Keycode, X11Error> {
    let setup = connection.setup();
    let count = setup
        .max_keycode
        .saturating_sub(setup.min_keycode)
        .saturating_add(1);
    let mapping = connection
        .get_keyboard_mapping(setup.min_keycode, count)?
        .reply()?;
    let stride = usize::from(mapping.keysyms_per_keycode);
    for (index, keysyms) in mapping.keysyms.chunks(stride).enumerate() {
        if keysyms.contains(&u32::from(b'c')) || keysyms.contains(&u32::from(b'C')) {
            return Ok(setup.min_keycode + index as u8);
        }
    }
    Err(X11Error::Operation(
        "could not find the C keycode in the X11 keyboard mapping".into(),
    ))
}

fn parse_work_area(values: &[u32]) -> Option<Rect> {
    let [x, y, width, height] = values else {
        return None;
    };
    let width = i32::try_from(*width).ok().filter(|width| *width > 0)?;
    let height = i32::try_from(*height).ok().filter(|height| *height > 0)?;
    Some(Rect {
        x: *x as i32,
        y: *y as i32,
        width: width as u32,
        height: height as u32,
    })
}

fn frame_extents(net_extents: &[u32], gtk_extents: &[u32]) -> FrameExtents {
    let extents = [net_extents, gtk_extents]
        .into_iter()
        .find(|extents| valid_frame_extents(extents));
    let Some([left, right, top, bottom]) = extents else {
        return FrameExtents::default();
    };
    FrameExtents {
        left: *left,
        right: *right,
        top: *top,
        bottom: *bottom,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MonitorGeometry {
    primary: bool,
    rect: Rect,
}

fn primary_candidate_index(
    candidates: &[WorkAreaCandidate],
    monitors: &[MonitorGeometry],
) -> Option<usize> {
    let mut primaries = monitors.iter().filter(|monitor| monitor.primary);
    let primary = primaries.next()?;
    if primaries.next().is_some() {
        return None;
    }
    let contained = candidates
        .iter()
        .filter(|candidate| {
            let candidate = candidate.rect;
            let monitor = primary.rect;
            i64::from(candidate.x) >= i64::from(monitor.x)
                && i64::from(candidate.y) >= i64::from(monitor.y)
                && i64::from(candidate.x) + i64::from(candidate.width)
                    <= i64::from(monitor.x) + i64::from(monitor.width)
                && i64::from(candidate.y) + i64::from(candidate.height)
                    <= i64::from(monitor.y) + i64::from(monitor.height)
        })
        .collect::<Vec<_>>();
    let [candidate] = contained.as_slice() else {
        return None;
    };
    Some(candidate.index)
}

fn outer_geometry(client: Rect, extents: FrameExtents) -> Rect {
    let width = u64::from(client.width)
        .saturating_add(u64::from(extents.left))
        .saturating_add(u64::from(extents.right));
    let height = u64::from(client.height)
        .saturating_add(u64::from(extents.top))
        .saturating_add(u64::from(extents.bottom));
    Rect {
        x: client.x.saturating_sub(extents.left as i32),
        y: client.y.saturating_sub(extents.top as i32),
        width: u32::try_from(width).unwrap_or(u32::MAX),
        height: u32::try_from(height).unwrap_or(u32::MAX),
    }
}

fn valid_frame_extents(values: &[u32]) -> bool {
    matches!(values, [left, right, top, bottom]
        if *left <= i32::MAX as u32
            && *right <= i32::MAX as u32
            && *top <= i32::MAX as u32
            && *bottom <= i32::MAX as u32)
}

fn gtk_workarea_property_name(desktop: u32) -> String {
    format!("_GTK_WORKAREAS_D{desktop}")
}

fn decode_property_u32(
    reply: &x11rb::protocol::xproto::GetPropertyReply,
    expected_type: Atom,
) -> Result<Vec<u32>, X11Error> {
    validate_property_u32(reply, expected_type)?;
    Ok(reply
        .value
        .chunks_exact(4)
        .map(|bytes| u32::from_ne_bytes(bytes.try_into().expect("four-byte chunk")))
        .collect())
}

fn validate_property_u32(
    reply: &x11rb::protocol::xproto::GetPropertyReply,
    expected_type: Atom,
) -> Result<(), X11Error> {
    if reply.type_ == AtomEnum::NONE.into() {
        return Err(X11Error::Operation("X11 property is missing".into()));
    }
    let any_type = AtomEnum::ANY.into();
    let accepted_type = if expected_type == any_type {
        [AtomEnum::WINDOW, AtomEnum::ATOM, AtomEnum::CARDINAL]
            .into_iter()
            .map(Atom::from)
            .any(|accepted| accepted == reply.type_)
    } else {
        reply.type_ == expected_type
    };
    if !accepted_type {
        return Err(X11Error::Operation(
            "X11 property has an unexpected type".into(),
        ));
    }
    if reply.format != 32 {
        return Err(X11Error::Operation(
            "X11 property has an unexpected format".into(),
        ));
    }
    if reply.bytes_after != 0 {
        return Err(X11Error::Operation("X11 property has trailing data".into()));
    }
    if reply.value_len != (reply.value.len() / 4) as u32 || reply.value.len() % 4 != 0 {
        return Err(X11Error::Operation(
            "X11 property has an invalid length".into(),
        ));
    }
    Ok(())
}

fn prohibited_state(
    states: &[u32],
    maximized_horz: Atom,
    maximized_vert: Atom,
    fullscreen: Atom,
) -> Option<SkipReason> {
    states.iter().find_map(|state| {
        if *state == maximized_horz || *state == maximized_vert {
            Some(SkipReason::Maximized)
        } else if *state == fullscreen {
            Some(SkipReason::Fullscreen)
        } else {
            None
        }
    })
}

fn prohibited_window_type(
    window_type: u32,
    normal: Atom,
    specific_types: &[(Atom, SkipReason)],
) -> Option<SkipReason> {
    if window_type == 0 || window_type == normal {
        return None;
    }
    Some(
        specific_types
            .iter()
            .find_map(|(atom, reason)| (*atom == window_type).then_some(*reason))
            .unwrap_or(SkipReason::NonNormalType),
    )
}

fn window_type_skip_reason(
    types: &[u32],
    normal: Atom,
    compatibility_types: &[Atom],
    specific_types: &[(Atom, SkipReason)],
) -> Option<SkipReason> {
    if let Some(reason) = types.iter().find_map(|window_type| {
        prohibited_window_type(*window_type, normal, specific_types)
            .filter(|reason| *reason != SkipReason::NonNormalType)
    }) {
        return Some(reason);
    }
    if types.is_empty() {
        return None;
    }
    if !types.contains(&normal) {
        return Some(SkipReason::NonNormalType);
    }
    (!types
        .iter()
        .all(|window_type| *window_type == normal || compatibility_types.contains(window_type)))
    .then_some(SkipReason::NonNormalType)
}

fn effective_window_types(types: &[u32], managed: bool, transient: bool, dialog: Atom) -> Vec<u32> {
    if !managed || !transient {
        return types.to_vec();
    }
    let mut types = types.to_vec();
    if types.is_empty() {
        types.push(dialog);
    }
    types
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum WorkAreaSourceChoice {
    Gtk(Vec<WorkAreaCandidate>),
    Net(WorkAreaSourceFallback),
}

fn choose_work_area_source(
    gtk_values: &[u32],
    has_gtk_property: bool,
    read_error: bool,
) -> WorkAreaSourceChoice {
    if read_error {
        return WorkAreaSourceChoice::Net(WorkAreaSourceFallback::GtkUnavailable);
    }
    if !has_gtk_property {
        return WorkAreaSourceChoice::Net(WorkAreaSourceFallback::GtkMissing);
    }
    match parse_gtk_work_areas(gtk_values) {
        Some(candidates) => WorkAreaSourceChoice::Gtk(candidates),
        None => WorkAreaSourceChoice::Net(WorkAreaSourceFallback::GtkMalformed),
    }
}

fn parse_gtk_work_areas(values: &[u32]) -> Option<Vec<WorkAreaCandidate>> {
    if values.is_empty() || values.len() % 4 != 0 {
        return None;
    }
    values
        .chunks_exact(4)
        .enumerate()
        .map(|(index, values)| {
            parse_work_area(values).map(|rect| WorkAreaCandidate { index, rect })
        })
        .collect()
}

fn current_desktop_from_values(
    desktop: Option<&u32>,
    desktop_count: Option<&u32>,
) -> Result<u32, String> {
    let desktop = desktop
        .copied()
        .ok_or_else(|| "_NET_CURRENT_DESKTOP is missing".to_owned())?;
    let desktop_count = desktop_count
        .copied()
        .ok_or_else(|| "_NET_NUMBER_OF_DESKTOPS is missing".to_owned())?;
    if desktop >= desktop_count {
        return Err(format!(
            "_NET_CURRENT_DESKTOP {desktop} is outside the desktop count {desktop_count}"
        ));
    }
    Ok(desktop)
}

fn net_work_area(values: &[u32], desktop: u32) -> Result<Rect, String> {
    if values.len() % 4 != 0 {
        return Err(format!("_NET_WORKAREA has invalid length {}", values.len()));
    }
    let offset = (desktop as usize)
        .checked_mul(4)
        .ok_or_else(|| "_NET_WORKAREA desktop offset overflow".to_owned())?;
    let area = values
        .get(offset..offset.saturating_add(4))
        .and_then(parse_work_area)
        .ok_or_else(|| format!("_NET_WORKAREA has no rectangle for desktop {desktop}"))?;
    if area.width == 0 || area.height == 0 {
        return Err(format!(
            "_NET_WORKAREA rectangle for desktop {desktop} is invalid"
        ));
    }
    Ok(area)
}

fn move_resize_flags() -> u32 {
    // Bits 8-11 request x, y, width and height. StaticGravity refers to the
    // client top-left, so move_resize_event translates the outer target using
    // the same frame extents that produced the outer geometry.
    let gravity: u32 = x11rb::protocol::xproto::Gravity::STATIC.into();
    (0b1111u32 << 8) | gravity
}

fn move_resize_event(window: Window, atom: Atom, target: MoveTarget) -> ClientMessageEvent {
    let client_x = target
        .outer_x
        .saturating_add_unsigned(target.frame_extents.left);
    let client_y = target
        .outer_y
        .saturating_add_unsigned(target.frame_extents.top);
    ClientMessageEvent::new(
        32,
        window,
        atom,
        ClientMessageData::from([
            move_resize_flags(),
            client_x as u32,
            client_y as u32,
            target.client_width,
            target.client_height,
        ]),
    )
}

fn trigger_modifier_masks() -> std::collections::HashSet<u16> {
    trigger_modifiers().into_iter().map(u16::from).collect()
}

fn classify_grab_error(error: &x11rb::errors::ReplyError) -> X11Error {
    match error {
        x11rb::errors::ReplyError::X11Error(details)
            if details.error_kind == x11rb::protocol::ErrorKind::Access =>
        {
            X11Error::TriggerConflict
        }
        x11rb::errors::ReplyError::X11Error(details) => {
            X11Error::Operation(format!("XGrabKey failed with {:?}", details.error_kind))
        }
        x11rb::errors::ReplyError::ConnectionError(error) => {
            X11Error::Operation(format!("X11 connection failed during XGrabKey: {error}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::COPY_DEPTH_FROM_PARENT;
    use x11rb::protocol::xproto::CreateWindowAux;
    use x11rb::wrapper::ConnectionExt as _;

    #[test]
    fn fixed_trigger_grabs_caps_and_num_lock_variants() {
        let modifiers = trigger_modifiers();
        assert_eq!(modifiers[0], ModMask::from((1u16 << 2) | (1u16 << 3)));
        assert!(modifiers[1].contains(ModMask::LOCK));
        assert!(modifiers[2].contains(ModMask::M2));
        assert!(modifiers[3].contains(ModMask::LOCK));
        assert!(modifiers[3].contains(ModMask::M2));
    }

    #[test]
    fn verified_gtk_work_area_is_one_xywh_rectangle() {
        assert_eq!(
            parse_work_area(&[54, 25, 1866, 1055]),
            Some(Rect {
                x: 54,
                y: 25,
                width: 1866,
                height: 1055,
            })
        );
    }

    #[test]
    fn randr_primary_monitor_maps_to_the_unique_work_area_inside_it() {
        let candidates = [
            WorkAreaCandidate {
                index: 4,
                rect: Rect {
                    x: 0,
                    y: 25,
                    width: 1_920,
                    height: 1_055,
                },
            },
            WorkAreaCandidate {
                index: 7,
                rect: Rect {
                    x: 1_920,
                    y: 25,
                    width: 1_280,
                    height: 1_055,
                },
            },
        ];
        let monitors = [
            MonitorGeometry {
                primary: false,
                rect: candidates[0].rect,
            },
            MonitorGeometry {
                primary: true,
                rect: Rect {
                    x: 1_920,
                    y: 0,
                    width: 1_280,
                    height: 1_080,
                },
            },
        ];

        assert_eq!(primary_candidate_index(&candidates, &monitors), Some(7));
    }

    #[test]
    fn unavailable_or_ambiguous_primary_monitor_does_not_guess() {
        let candidates = [
            WorkAreaCandidate {
                index: 0,
                rect: Rect {
                    x: 0,
                    y: 25,
                    width: 1_920,
                    height: 1_055,
                },
            },
            WorkAreaCandidate {
                index: 1,
                rect: Rect {
                    x: 1_920,
                    y: 25,
                    width: 1_280,
                    height: 1_055,
                },
            },
        ];

        assert_eq!(primary_candidate_index(&candidates, &[]), None);
        assert_eq!(
            primary_candidate_index(
                &candidates[..2],
                &[MonitorGeometry {
                    primary: true,
                    rect: Rect {
                        x: 300,
                        y: 25,
                        width: 1_320,
                        height: 1_055,
                    },
                }],
            ),
            None
        );
        assert_eq!(
            primary_candidate_index(
                &candidates,
                &[
                    MonitorGeometry {
                        primary: true,
                        rect: candidates[0].rect,
                    },
                    MonitorGeometry {
                        primary: true,
                        rect: candidates[1].rect,
                    },
                ],
            ),
            None
        );
        assert_eq!(
            primary_candidate_index(
                &[],
                &[MonitorGeometry {
                    primary: true,
                    rect: Rect {
                        x: 0,
                        y: 25,
                        width: 1_920,
                        height: 1_055,
                    },
                }],
            ),
            None,
            "_NET_WORKAREA may exclude panels and must not be treated as monitor geometry"
        );
    }

    #[test]
    fn gtk_work_area_property_name_uses_the_current_desktop() {
        assert_eq!(gtk_workarea_property_name(0), "_GTK_WORKAREAS_D0");
        assert_eq!(gtk_workarea_property_name(12), "_GTK_WORKAREAS_D12");
    }

    #[test]
    fn malformed_gtk_work_area_is_not_guessed() {
        assert_eq!(parse_work_area(&[]), None);
        assert_eq!(parse_work_area(&[0, 0, 1920]), None);
        assert_eq!(parse_work_area(&[0, 0, 1920, 1080, 1]), None);
        assert_eq!(parse_work_area(&[0, 0, 0, 1080]), None);
        assert_eq!(parse_work_area(&[0, 0, 1920, 0]), None);
        assert_eq!(parse_work_area(&[0, 0, u32::MAX, 1080]), None);
        assert_eq!(parse_work_area(&[0, 0, 1920, u32::MAX]), None);
        assert_eq!(
            parse_work_area(&[u32::MAX, u32::MAX, 1920, 1080]),
            Some(Rect {
                x: -1,
                y: -1,
                width: 1920,
                height: 1080,
            })
        );
    }

    #[test]
    fn verified_gtk_layout_accepts_multiple_four_cardinal_rectangles_in_order() {
        assert_eq!(
            parse_gtk_work_areas(&[
                0,
                25,
                1_000,
                1_055,
                1_000,
                25,
                1_920,
                1_055,
                -1_600_i32 as u32,
                -200_i32 as u32,
                1_600,
                900,
            ]),
            Some(vec![
                WorkAreaCandidate {
                    index: 0,
                    rect: Rect {
                        x: 0,
                        y: 25,
                        width: 1_000,
                        height: 1_055,
                    },
                },
                WorkAreaCandidate {
                    index: 1,
                    rect: Rect {
                        x: 1_000,
                        y: 25,
                        width: 1_920,
                        height: 1_055,
                    },
                },
                WorkAreaCandidate {
                    index: 2,
                    rect: Rect {
                        x: -1_600,
                        y: -200,
                        width: 1_600,
                        height: 900,
                    },
                },
            ])
        );
    }

    #[test]
    fn any_malformed_gtk_rectangle_rejects_the_whole_layout() {
        assert_eq!(
            parse_gtk_work_areas(&[0, 0, 1_920, 1_080, 1_920, 0, 0, 1_080]),
            None
        );
        assert_eq!(
            parse_gtk_work_areas(&[0, 0, 1_920, 1_080, 1_920, 0, 1_920]),
            None
        );
    }

    #[test]
    fn net_frame_extents_take_priority_over_gtk_and_set_the_outer_origin() {
        let client = Rect {
            x: 153,
            y: 120,
            width: 500,
            height: 300,
        };
        assert_eq!(
            outer_geometry(client, frame_extents(&[10, 12, 20, 22], &[99, 99, 99, 99])),
            Rect {
                x: 143,
                y: 100,
                width: 522,
                height: 342,
            }
        );
    }

    #[test]
    fn gtk_frame_extents_are_used_when_net_extents_are_missing_or_malformed() {
        let client = Rect {
            x: 153,
            y: 120,
            width: 500,
            height: 300,
        };
        assert_eq!(
            outer_geometry(client, frame_extents(&[], &[10, 12, 20, 22])),
            Rect {
                x: 143,
                y: 100,
                width: 522,
                height: 342,
            }
        );
        assert_eq!(
            outer_geometry(client, frame_extents(&[10, 12, 20], &[10, 12, 20, 22])),
            Rect {
                x: 143,
                y: 100,
                width: 522,
                height: 342,
            }
        );
    }

    #[test]
    fn missing_frame_extents_use_client_absolute_geometry() {
        let client = Rect {
            x: -50,
            y: -20,
            width: 500,
            height: 300,
        };
        assert_eq!(outer_geometry(client, frame_extents(&[], &[])), client);
    }

    #[test]
    fn non_positive_net_workarea_is_rejected() {
        assert!(net_work_area(&[0, 0, 0, 1080], 0).is_err());
        assert!(net_work_area(&[0, 0, 1920, 0], 0).is_err());
    }

    #[test]
    fn malformed_net_workarea_length_is_rejected() {
        let values = [0, 0, 1920, 1080, 0];
        assert_eq!(
            net_work_area(&values, 0),
            Err("_NET_WORKAREA has invalid length 5".to_owned())
        );
    }

    #[test]
    fn invalid_workarea_type_format_or_truncation_is_not_used() {
        let cardinal = AtomEnum::CARDINAL.into();
        let replies = [
            property_reply(AtomEnum::STRING.into(), 32, 0, 4, vec![0; 16]),
            property_reply(cardinal, 8, 0, 4, vec![0; 4]),
            property_reply(cardinal, 32, 1, 4, vec![0; 16]),
            property_reply(cardinal, 32, 0, 4, vec![0; 8]),
        ];
        for reply in replies {
            assert!(
                decode_property_u32(&reply, cardinal).is_err(),
                "invalid property metadata must be rejected"
            );
        }
    }

    #[test]
    fn any_type_u32_properties_accept_ewmh_window_atom_and_cardinal_types() {
        let values = 0x89ab_cdef_u32.to_ne_bytes();
        for property_type in [AtomEnum::WINDOW, AtomEnum::ATOM, AtomEnum::CARDINAL] {
            let reply = property_reply(property_type.into(), 32, 0, 1, values.to_vec());
            assert_eq!(
                decode_property_u32(&reply, AtomEnum::ANY.into()).expect("valid property decodes"),
                vec![0x89ab_cdef]
            );
        }
    }

    #[test]
    fn any_type_u32_properties_reject_invalid_format_and_truncation() {
        let any = AtomEnum::ANY.into();
        let replies = [
            property_reply(AtomEnum::WINDOW.into(), 8, 0, 4, vec![0; 4]),
            property_reply(AtomEnum::ATOM.into(), 32, 1, 4, vec![0; 16]),
            property_reply(AtomEnum::CARDINAL.into(), 32, 0, 2, vec![0; 4]),
            property_reply(AtomEnum::CARDINAL.into(), 32, 0, 1, vec![0; 3]),
        ];
        for reply in replies {
            assert!(
                decode_property_u32(&reply, any).is_err(),
                "invalid property metadata must be rejected"
            );
        }
    }

    #[test]
    fn any_type_u32_properties_reject_unexpected_32_bit_types() {
        let reply = property_reply(AtomEnum::STRING.into(), 32, 0, 1, vec![0; 4]);
        assert!(
            decode_property_u32(&reply, AtomEnum::ANY.into()).is_err(),
            "unexpected property type must be rejected"
        );
    }

    #[test]
    fn required_supported_atoms_must_have_atom_32_metadata_and_no_truncation() {
        let atom = AtomEnum::ATOM.into();
        let replies = [
            property_reply(AtomEnum::NONE.into(), 0, 0, 0, Vec::new()),
            property_reply(AtomEnum::CARDINAL.into(), 32, 0, 4, vec![0; 16]),
            property_reply(atom, 8, 0, 4, vec![0; 4]),
            property_reply(atom, 32, 1, 4, vec![0; 16]),
            property_reply(atom, 32, 0, 4, vec![0; 8]),
        ];
        for reply in replies {
            assert!(
                validate_property_u32(&reply, atom).is_err(),
                "invalid _NET_SUPPORTED must fail startup"
            );
        }
    }

    #[test]
    fn required_root_properties_distinguish_missing_wrong_type_format_and_truncation() {
        let missing = property_reply(AtomEnum::NONE.into(), 0, 0, 0, Vec::new());
        let wrong_type = property_reply(AtomEnum::STRING.into(), 32, 0, 1, vec![0; 4]);
        let wrong_format = property_reply(AtomEnum::WINDOW.into(), 8, 0, 1, vec![0; 1]);
        let truncated = property_reply(AtomEnum::WINDOW.into(), 32, 4, 1, vec![0; 4]);

        assert!(matches!(
            validate_required_property(
                &missing,
                AtomEnum::WINDOW.into(),
                NET_ACTIVE_WINDOW,
                |values| values.len() == 1,
            ),
            Err(X11Error::MissingCapability(NET_ACTIVE_WINDOW))
        ));
        for reply in [wrong_type, wrong_format, truncated] {
            assert!(matches!(
                validate_required_property(
                    &reply,
                    AtomEnum::WINDOW.into(),
                    NET_ACTIVE_WINDOW,
                    |values| values.len() == 1,
                ),
                Err(X11Error::InvalidCapability(NET_ACTIVE_WINDOW))
            ));
        }
    }

    #[test]
    fn required_workarea_has_at_least_one_complete_rectangle() {
        let cardinal = AtomEnum::CARDINAL.into();
        let valid = property_reply(cardinal, 32, 0, 4, u32_values_bytes(&[1, 2, 3, 4]));
        assert!(
            validate_required_property(&valid, cardinal, NET_WORKAREA, |values| {
                values.len() >= 4 && values.len() % 4 == 0
            })
            .is_ok()
        );

        let too_short = property_reply(cardinal, 32, 0, 3, vec![0; 12]);
        let partial_rectangle = property_reply(cardinal, 32, 0, 5, vec![0; 20]);
        for reply in [too_short, partial_rectangle] {
            assert!(matches!(
                validate_required_property(&reply, cardinal, NET_WORKAREA, |values| {
                    values.len() >= 4 && values.len() % 4 == 0
                }),
                Err(X11Error::InvalidCapability(NET_WORKAREA))
            ));
        }
    }

    #[test]
    fn missing_gtk_work_area_falls_back_to_net_workarea() {
        let net = [0, 0, 1920, 1080];
        assert_eq!(
            choose_work_area_source(&[], false, false),
            WorkAreaSourceChoice::Net(WorkAreaSourceFallback::GtkMissing)
        );
        assert_eq!(
            net_work_area(&net, 0),
            Ok(Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            })
        );
    }

    #[test]
    fn malformed_gtk_work_area_falls_back_to_net_workarea() {
        assert_eq!(
            choose_work_area_source(&[0, 0, 1920], true, false),
            WorkAreaSourceChoice::Net(WorkAreaSourceFallback::GtkMalformed)
        );
        assert_eq!(
            choose_work_area_source(&[0, 0, 1920, 1080], true, false),
            WorkAreaSourceChoice::Gtk(vec![WorkAreaCandidate {
                index: 0,
                rect: Rect {
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080,
                },
            }])
        );
    }

    #[test]
    fn invalid_net_workarea_does_not_fall_back_to_guessed_geometry() {
        assert!(net_work_area(&[], 0).is_err());
        assert!(net_work_area(&[0, 0, 1920, 0], 0).is_err());
        assert!(net_work_area(&[0, 0, 1920, 1080], 1).is_err());
    }

    #[test]
    fn missing_or_out_of_range_desktop_is_rejected() {
        assert_eq!(
            current_desktop_from_values(None, Some(&2)),
            Err("_NET_CURRENT_DESKTOP is missing".to_owned())
        );
        assert_eq!(
            current_desktop_from_values(Some(&2), Some(&2)),
            Err("_NET_CURRENT_DESKTOP 2 is outside the desktop count 2".to_owned())
        );
        assert_eq!(current_desktop_from_values(Some(&1), Some(&2)), Ok(1));
    }

    #[test]
    fn transient_window_without_window_type_is_a_dialog() {
        let dialog = 7;
        let types = effective_window_types(&[], true, true, dialog);
        assert_eq!(types, vec![dialog]);
        assert_eq!(types.len(), 1);
    }

    #[test]
    fn transient_window_with_explicit_normal_type_stays_normal() {
        let types = effective_window_types(&[8], true, true, 7);
        assert_eq!(types, vec![8]);
    }

    #[test]
    fn normal_plus_kde_override_requires_the_explicit_compatibility_set() {
        let normal = 100;
        let kde_override = 200;
        let types = [kde_override, normal];
        let specific_types = [(201, SkipReason::Dialog)];

        assert_eq!(
            window_type_skip_reason(&types, normal, &[], &specific_types),
            Some(SkipReason::NonNormalType)
        );
        assert_eq!(
            window_type_skip_reason(&types, normal, &[kde_override], &specific_types),
            None
        );
    }

    #[test]
    fn every_special_window_type_has_a_specific_skip_reason() {
        let normal = 100;
        let specific_types = [
            (1, SkipReason::Desktop),
            (2, SkipReason::Dock),
            (3, SkipReason::Toolbar),
            (4, SkipReason::Menu),
            (5, SkipReason::Utility),
            (6, SkipReason::Splash),
            (7, SkipReason::Dialog),
            (8, SkipReason::DropdownMenu),
            (9, SkipReason::PopupMenu),
            (10, SkipReason::Tooltip),
            (11, SkipReason::Notification),
            (12, SkipReason::Combo),
            (13, SkipReason::Dnd),
        ];
        for (window_type, expected) in specific_types {
            assert_eq!(
                prohibited_window_type(window_type, normal, &specific_types),
                Some(expected)
            );
        }
        assert_eq!(prohibited_window_type(0, normal, &specific_types), None);
        assert_eq!(
            prohibited_window_type(normal, normal, &specific_types),
            None
        );
        assert_eq!(
            prohibited_window_type(99, normal, &specific_types),
            Some(SkipReason::NonNormalType)
        );
    }

    #[test]
    #[ignore = "mutates X11 root properties; run serially on isolated Xvfb"]
    fn isolated_x11_workarea_validation_and_transient_dialog_classification() {
        let _serial = isolated_x11_test_lock();
        let display = std::env::var("WCENTER_TEST_DISPLAY")
            .expect("set WCENTER_TEST_DISPLAY to an isolated Xvfb display");
        let (connection, screen_number) =
            x11rb::connect(Some(&display)).expect("connect to isolated Xvfb");
        let root = connection.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&connection).expect("intern EWMH atoms");
        let supported = intern(&connection, "_NET_SUPPORTED").expect("intern supported");
        connection
            .change_property32(
                x11rb::protocol::xproto::PropMode::REPLACE,
                root,
                supported,
                AtomEnum::ATOM,
                &[
                    atoms.current_window,
                    atoms.workarea,
                    atoms.move_resize_window,
                ],
            )
            .expect("set supported atoms")
            .check()
            .expect("supported atoms accepted");
        set_property32(
            &connection,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[0],
        );
        set_cardinal(&connection, root, atoms.workarea, &[0, 0, 1, 1]);
        atoms
            .verify_mandatory(&connection, root)
            .expect("mandatory atoms accepted");

        let window = make_window(&connection, root);
        let types = read_property(&connection, window, atoms.window_type);
        assert!(types.is_empty());
        set_cardinal(&connection, window, atoms.transient_for, &[root]);
        let transient =
            read_property(&connection, window, atoms.transient_for).first() == Some(&root);
        let types = effective_window_types(&types, true, transient, atoms.dialog);
        assert_eq!(types, vec![atoms.dialog]);
        assert_eq!(
            types.iter().find_map(|ty| prohibited_window_type(
                *ty,
                atoms.normal,
                &atoms.special_window_types(),
            )),
            Some(SkipReason::Dialog)
        );

        set_cardinal(&connection, root, atoms.current_desktop, &[1]);
        set_cardinal(&connection, root, atoms.number_of_desktops, &[2]);
        connection
            .delete_property(
                root,
                intern(&connection, "_GTK_WORKAREAS_D1").expect("intern GTK desktop 1"),
            )
            .expect("delete GTK desktop work area")
            .check()
            .expect("GTK desktop work area deleted");
        let system = X11WindowSystem {
            connection,
            root,
            atoms,
            trigger_keycode: 0,
            grabbed_keys: Mutex::new(Vec::new()),
        };
        let error = system
            .work_areas_for_current_desktop()
            .expect_err("missing work area must be an error");
        assert!(error.to_string().contains("_NET_WORKAREA"));

        set_cardinal(
            &system.connection,
            system.root,
            system.atoms.workarea,
            &[10, 20, 1800, 1000, 30, 40, 1700, 900],
        );
        assert_eq!(
            read_property(&system.connection, system.root, system.atoms.workarea),
            vec![10, 20, 1800, 1000, 30, 40, 1700, 900,]
        );
        let raw = system
            .read_nonempty_property_u32_as(
                system.root,
                system.atoms.workarea,
                AtomEnum::CARDINAL.into(),
            )
            .expect("raw work area decodes");
        assert_eq!(raw, vec![10, 20, 1800, 1000, 30, 40, 1700, 900]);
        let gtk = system.read_gtk_work_area(1);
        assert!(matches!(gtk, Ok(None)));
        assert_eq!(
            system
                .work_areas_for_current_desktop()
                .expect("desktop 1 work area"),
            WorkAreaSnapshot {
                candidates: vec![WorkAreaCandidate {
                    index: 0,
                    rect: Rect {
                        x: 30,
                        y: 40,
                        width: 1700,
                        height: 900,
                    },
                }],
                primary_index: None,
                source: WorkAreaSource::NetCurrentDesktop,
                source_fallback: Some(WorkAreaSourceFallback::GtkMissing),
                diagnostics: Vec::new(),
            }
        );

        set_cardinal(
            &system.connection,
            system.root,
            intern(&system.connection, "_GTK_WORKAREAS_D1").expect("intern GTK work area"),
            &[30, 40, 1700, 900, 30, 40, 1700, 900],
        );
        assert_eq!(
            system
                .work_areas_for_current_desktop()
                .expect("desktop 1 GTK work area"),
            WorkAreaSnapshot {
                candidates: vec![
                    WorkAreaCandidate {
                        index: 0,
                        rect: Rect {
                            x: 30,
                            y: 40,
                            width: 1700,
                            height: 900,
                        },
                    },
                    WorkAreaCandidate {
                        index: 1,
                        rect: Rect {
                            x: 30,
                            y: 40,
                            width: 1700,
                            height: 900,
                        },
                    }
                ],
                primary_index: None,
                source: WorkAreaSource::GtkPerDesktop,
                source_fallback: None,
                diagnostics: Vec::new(),
            }
        );
        system
            .connection
            .delete_property(
                system.root,
                intern(&system.connection, "_GTK_WORKAREAS_D1").expect("intern GTK work area"),
            )
            .expect("delete GTK work area")
            .check()
            .expect("GTK work area deleted");

        set_cardinal(
            &system.connection,
            system.root,
            system.atoms.current_desktop,
            &[2],
        );
        assert!(system.work_areas_for_current_desktop().is_err());
        set_cardinal(
            &system.connection,
            system.root,
            system.atoms.current_desktop,
            &[1],
        );
        system
            .connection
            .change_property8(
                x11rb::protocol::xproto::PropMode::REPLACE,
                system.root,
                system.atoms.workarea,
                AtomEnum::STRING,
                b"not a work area",
            )
            .expect("set invalid work-area type")
            .check()
            .expect("invalid work-area type accepted");
        assert!(system.work_areas_for_current_desktop().is_err());

        system
            .connection
            .destroy_window(window)
            .expect("destroy test window")
            .check()
            .expect("test window destroyed");
        drop(system);
    }

    #[test]
    #[ignore = "mutates X11 root properties; run serially on isolated Xvfb"]
    fn isolated_x11_startup_capabilities_reject_invalid_root_properties() {
        let _serial = isolated_x11_test_lock();
        let display = std::env::var("WCENTER_TEST_DISPLAY")
            .expect("set WCENTER_TEST_DISPLAY to an isolated Xvfb display");
        let (connection, screen_number) =
            x11rb::connect(Some(&display)).expect("connect to isolated Xvfb");
        let root = connection.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&connection).expect("intern EWMH atoms");
        let supported = intern(&connection, "_NET_SUPPORTED").expect("intern supported");
        set_property32(
            &connection,
            root,
            supported,
            AtomEnum::ATOM.into(),
            &[
                atoms.current_window,
                atoms.workarea,
                atoms.move_resize_window,
            ],
        );
        set_property32(
            &connection,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[0],
        );
        set_cardinal(&connection, root, atoms.workarea, &[0, 0, 1920, 1080]);
        atoms
            .verify_mandatory(&connection, root)
            .expect("missing, zero, and malformed dynamic values remain ready");

        for (property, type_, values) in [
            (supported, AtomEnum::CARDINAL.into(), vec![0]),
            (atoms.current_window, AtomEnum::STRING.into(), vec![0]),
            (atoms.workarea, AtomEnum::WINDOW.into(), vec![0]),
        ] {
            set_property32(&connection, root, property, type_, &values);
            assert!(
                atoms.verify_mandatory(&connection, root).is_err(),
                "wrong type must fail readiness"
            );
        }

        set_cardinal(&connection, root, atoms.workarea, &[0, 0, 1920, 1080, 1, 2]);
        assert!(
            atoms.verify_mandatory(&connection, root).is_err(),
            "partial Work area rectangle must fail readiness"
        );

        set_property32(
            &connection,
            root,
            supported,
            AtomEnum::ATOM.into(),
            &[
                atoms.current_window,
                atoms.workarea,
                atoms.move_resize_window,
            ],
        );
        set_cardinal(&connection, root, atoms.workarea, &[0, 0, 1920, 1080]);
        let current_window = make_window(&connection, root);
        set_property32(
            &connection,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[current_window],
        );
        connection
            .delete_property(root, atoms.workarea)
            .expect("delete work area")
            .check()
            .expect("delete property accepted");
        assert!(matches!(
            atoms.verify_mandatory(&connection, root),
            Err(X11Error::MissingCapability(NET_WORKAREA))
        ));

        connection
            .destroy_window(current_window)
            .expect("destroy current window")
            .check()
            .expect("current window destroyed");
    }

    #[test]
    #[ignore = "mutates X11 root properties; run serially on isolated Xvfb"]
    fn isolated_x11_snapshot_reads_window_atom_and_cardinal_properties() {
        let _serial = isolated_x11_test_lock();
        let display = std::env::var("WCENTER_TEST_DISPLAY")
            .expect("set WCENTER_TEST_DISPLAY to an isolated Xvfb display");
        let (connection, screen_number) =
            x11rb::connect(Some(&display)).expect("connect to isolated Xvfb");
        let root = connection.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&connection).expect("intern EWMH atoms");
        let supported = intern(&connection, "_NET_SUPPORTED").expect("intern supported");
        connection
            .change_property32(
                x11rb::protocol::xproto::PropMode::REPLACE,
                root,
                supported,
                AtomEnum::ATOM,
                &[
                    atoms.current_window,
                    atoms.workarea,
                    atoms.move_resize_window,
                ],
            )
            .expect("set supported atoms")
            .check()
            .expect("supported atoms accepted");

        let window = make_window(&connection, root);
        let foreign_window = make_window(&connection, root);
        set_property32(
            &connection,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        let current = read_property(&connection, root, atoms.current_window);
        assert_eq!(current, vec![window]);

        set_property32(
            &connection,
            window,
            atoms.window_type,
            AtomEnum::ATOM.into(),
            &[atoms.normal],
        );
        let window_types = read_property(&connection, window, atoms.window_type);
        assert_eq!(window_types, vec![atoms.normal]);
        assert!(!window_types.contains(&foreign_window));

        set_property32(
            &connection,
            window,
            atoms.net_frame_extents,
            AtomEnum::CARDINAL.into(),
            &[11, 13, 17, 19],
        );
        let extents = read_property(&connection, window, atoms.net_frame_extents);
        assert_eq!(extents, vec![11, 13, 17, 19]);

        for property in [atoms.window_type, atoms.net_frame_extents] {
            let reply = connection
                .get_property(false, foreign_window, property, AtomEnum::ANY, 0, u32::MAX)
                .expect("read property")
                .reply()
                .expect("property reply");
            assert!(
                reply.type_ == AtomEnum::NONE.into(),
                "a property set on another window must not appear on this window"
            );
        }

        connection
            .destroy_window(foreign_window)
            .expect("destroy foreign window")
            .check()
            .expect("foreign window destroyed");
        connection
            .destroy_window(window)
            .expect("destroy test window")
            .check()
            .expect("test window destroyed");
    }

    fn connect_isolated_x11() -> (RustConnection, usize) {
        let display = std::env::var("WCENTER_TEST_DISPLAY")
            .expect("set WCENTER_TEST_DISPLAY to an isolated Xvfb display");
        assert!(
            display.starts_with(':'),
            "X11 integration tests must target an isolated DISPLAY"
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match x11rb::connect(Some(&display)) {
                Ok(connection) => return connection,
                Err(x11rb::errors::ConnectError::IoError(_))
                    if std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(error) => panic!("connect to isolated Xvfb: {error:?}"),
            }
        }
    }

    fn isolated_x11_test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn subscribe_to_root_move_messages(
        connection: &RustConnection,
        root: Window,
        window_manager_owns_redirect: bool,
    ) {
        let mask = if window_manager_owns_redirect {
            EventMask::SUBSTRUCTURE_NOTIFY
        } else {
            EventMask::SUBSTRUCTURE_REDIRECT
        };
        connection
            .change_window_attributes(
                root,
                &x11rb::protocol::xproto::ChangeWindowAttributesAux::new().event_mask(mask),
            )
            .expect("subscribe to root move messages")
            .check()
            .expect("root event subscription accepted");
    }

    fn set_minimal_ewmh_root(connection: &RustConnection, root: Window, atoms: &Atoms) {
        let supported = intern(connection, "_NET_SUPPORTED").expect("intern supported");
        set_property32(
            connection,
            root,
            supported,
            AtomEnum::ATOM.into(),
            &[
                atoms.current_window,
                atoms.workarea,
                atoms.move_resize_window,
            ],
        );
        set_property32(
            connection,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[0],
        );
        set_cardinal(connection, root, atoms.workarea, &[0, 0, 1280, 1024]);
        set_cardinal(connection, root, atoms.current_desktop, &[0]);
        set_cardinal(connection, root, atoms.number_of_desktops, &[2]);
        set_property32(
            connection,
            root,
            atoms.client_list,
            AtomEnum::WINDOW.into(),
            &[],
        );
    }

    #[test]
    #[ignore = "requires isolated GNOME Shell/Mutter Xorg; run with WCENTER_TEST_DISPLAY"]
    fn isolated_mutter_x11_primary_monitor_maps_to_gtk_work_area() {
        let _serial = isolated_x11_test_lock();
        let display = std::env::var("WCENTER_TEST_DISPLAY")
            .expect("set WCENTER_TEST_DISPLAY to an isolated GNOME Shell Xorg display");
        let (connection, screen_number) =
            x11rb::connect(Some(&display)).expect("connect to isolated display");
        let root = connection.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&connection).expect("intern EWMH atoms");
        let system = X11WindowSystem {
            connection,
            root,
            atoms,
            trigger_keycode: 0,
            grabbed_keys: Mutex::new(Vec::new()),
        };
        set_cardinal(&system.connection, root, system.atoms.current_desktop, &[0]);
        set_cardinal(
            &system.connection,
            root,
            system.atoms.number_of_desktops,
            &[1],
        );
        let primary = system
            .randr_primary_monitor()
            .expect("query RandR primary monitor")
            .expect("GNOME Shell exposes one primary monitor");
        set_cardinal(
            &system.connection,
            root,
            system.atoms.workarea,
            &[
                primary.rect.x as u32,
                primary.rect.y as u32,
                primary.rect.width,
                primary.rect.height,
            ],
        );
        system
            .connection
            .delete_property(
                root,
                intern(&system.connection, "_GTK_WORKAREAS_D0")
                    .expect("intern GTK Work area property"),
            )
            .expect("delete GTK Work area")
            .check()
            .expect("GTK Work area deleted");
        let fallback = system
            .work_areas()
            .expect("read Mutter _NET_WORKAREA fallback");
        assert_eq!(fallback.source, WorkAreaSource::NetCurrentDesktop);
        assert_eq!(fallback.primary_index, Some(0));
        assert!(primary.primary);
        let desktop_work_area = Rect {
            x: primary.rect.x,
            y: primary.rect.y,
            width: primary.rect.width,
            height: primary.rect.height,
        };
        let candidates = vec![
            WorkAreaCandidate {
                index: 0,
                rect: Rect {
                    x: desktop_work_area.x - 10,
                    y: desktop_work_area.y,
                    width: desktop_work_area.width,
                    height: desktop_work_area.height,
                },
            },
            WorkAreaCandidate {
                index: 1,
                rect: desktop_work_area,
            },
        ];
        assert_eq!(system.primary_candidate_index(&candidates).0, Some(1));
    }

    #[test]
    #[ignore = "requires isolated Xvfb; run with WCENTER_TEST_DISPLAY"]
    fn isolated_x11_trigger_snapshot_rereads_desktop_current_window_and_work_areas() {
        let _serial = isolated_x11_test_lock();
        let (client, screen_number) = connect_isolated_x11();
        let (connection, _) = connect_isolated_x11();
        let root = connection.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&connection).expect("intern EWMH atoms");
        set_minimal_ewmh_root(&client, root, &atoms);

        let first = make_managed_normal_window(&client, root, &atoms, 10, 20, 300, 200);
        let second = make_managed_normal_window(&client, root, &atoms, 700, 300, 400, 250);
        set_property32(
            &client,
            root,
            atoms.client_list,
            AtomEnum::WINDOW.into(),
            &[first, second],
        );
        set_property32(
            &client,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[first],
        );
        set_cardinal(
            &client,
            root,
            atoms.workarea,
            &[10, 20, 1_260, 1_000, 20, 40, 1_000, 800, 300, 60, 900, 700],
        );
        set_cardinal(
            &client,
            root,
            intern(&client, "_GTK_WORKAREAS_D0").expect("intern GTK desktop 0"),
            &[10, 20, 600, 900, 610, 20, 660, 900],
        );
        set_cardinal(
            &client,
            root,
            intern(&client, "_GTK_WORKAREAS_D1").expect("intern GTK desktop 1"),
            &[-1_280_i32 as u32, 10, 1_280, 900, 0, 10, 1_000, 900],
        );

        let system = X11WindowSystem {
            connection,
            root,
            atoms,
            trigger_keycode: 0,
            grabbed_keys: Mutex::new(Vec::new()),
        };

        assert_eq!(
            system
                .work_areas()
                .expect("desktop 0 Work areas")
                .candidates,
            vec![
                WorkAreaCandidate {
                    index: 0,
                    rect: Rect {
                        x: 10,
                        y: 20,
                        width: 600,
                        height: 900,
                    },
                },
                WorkAreaCandidate {
                    index: 1,
                    rect: Rect {
                        x: 610,
                        y: 20,
                        width: 660,
                        height: 900,
                    },
                },
            ]
        );
        assert_eq!(
            system
                .snapshot_current_window()
                .expect("first snapshot")
                .expect("window")
                .window,
            first as usize
        );

        set_cardinal(&client, system.root, system.atoms.current_desktop, &[1]);
        set_property32(
            &client,
            system.root,
            system.atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[second],
        );
        assert_eq!(
            system
                .work_areas()
                .expect("desktop 1 Work areas")
                .candidates,
            vec![
                WorkAreaCandidate {
                    index: 0,
                    rect: Rect {
                        x: -1_280,
                        y: 10,
                        width: 1_280,
                        height: 900,
                    },
                },
                WorkAreaCandidate {
                    index: 1,
                    rect: Rect {
                        x: 0,
                        y: 10,
                        width: 1_000,
                        height: 900,
                    },
                },
            ]
        );
        assert_eq!(
            system
                .snapshot_current_window()
                .expect("second snapshot")
                .expect("window")
                .window,
            second as usize
        );

        client
            .destroy_window(first)
            .expect("destroy first window")
            .check()
            .expect("first window destroyed");
        client
            .destroy_window(second)
            .expect("destroy second window")
            .check()
            .expect("second window destroyed");
    }

    #[test]
    #[ignore = "requires isolated GNOME Shell/Mutter Xorg; run with WCENTER_TEST_DISPLAY"]
    fn isolated_mutter_x11_centered_outer_frame_has_no_gravity_offset() {
        let _serial = isolated_x11_test_lock();
        let (connection, screen_number) = connect_isolated_x11();
        let root = connection.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&connection).expect("intern EWMH atoms");
        let window = make_managed_normal_window(&connection, root, &atoms, 200, 150, 500, 300);
        let normal = atoms.normal;
        let move_action = atoms.move_action;
        let window_type_atom = atoms.window_type;
        let allowed_actions_atom = atoms.allowed_actions;
        set_property32(
            &connection,
            window,
            window_type_atom,
            AtomEnum::ATOM.into(),
            &[normal],
        );
        set_property32(
            &connection,
            window,
            allowed_actions_atom,
            AtomEnum::ATOM.into(),
            &[move_action],
        );
        let system = X11WindowSystem {
            connection,
            root,
            atoms,
            trigger_keycode: 0,
            grabbed_keys: Mutex::new(Vec::new()),
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let snapshot = loop {
            let snapshot = system
                .read_window_snapshot(window)
                .expect("direct Mutter synthetic window snapshot")
                .expect("Mutter decorated the synthetic window");
            if snapshot.frame_extents != FrameExtents::default() {
                break snapshot;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for Mutter frame extents"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(snapshot.client_geometry.width, 500);
        assert_eq!(snapshot.client_geometry.height, 300);
        assert!(snapshot.frame_extents.top > 0);

        let work_area = system
            .work_areas()
            .expect("read Mutter Work area")
            .candidates
            .into_iter()
            .next()
            .expect("one Work area");
        let target = crate::application::center(work_area.rect, snapshot.outer_geometry);
        system
            .move_window_keep_size(
                window as usize,
                MoveTarget {
                    outer_x: target.x,
                    outer_y: target.y,
                    client_width: snapshot.client_geometry.width,
                    client_height: snapshot.client_geometry.height,
                    frame_extents: snapshot.frame_extents,
                },
            )
            .expect("move through EWMH StaticGravity");
        system.connection.sync().expect("flush move");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let observed = loop {
            let current = system
                .read_window_snapshot(window)
                .expect("direct Mutter snapshot after move")
                .expect("synthetic window after move");
            if current.outer_geometry.x == target.x && current.outer_geometry.y == target.y {
                break current;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for outer target {target:?}, observed {current:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(observed.client_geometry.width, 500);
        assert_eq!(observed.client_geometry.height, 300);
        let x_error = (observed.outer_geometry.center().x - work_area.rect.center().x).abs();
        let y_error = (observed.outer_geometry.center().y - work_area.rect.center().y).abs();
        assert!(x_error <= 2, "outer x center error was {x_error}px");
        assert!(y_error <= 2, "outer y center error was {y_error}px");

        system
            .connection
            .destroy_window(window)
            .expect("destroy Mutter synthetic window")
            .check()
            .expect("synthetic window destroyed");
    }

    #[test]
    #[ignore = "requires isolated Xvfb; run with WCENTER_TEST_DISPLAY"]
    fn isolated_x11_service_centers_an_oversized_managed_window_without_resizing() {
        let _serial = isolated_x11_test_lock();
        let (client, screen_number) = connect_isolated_x11();
        let (connection, _) = connect_isolated_x11();
        let root = client.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&client).expect("intern EWMH atoms");
        set_minimal_ewmh_root(&client, root, &atoms);
        let window = make_managed_normal_window(&client, root, &atoms, 20, 30, 700, 1_200);
        subscribe_to_root_move_messages(&client, root, true);
        set_property32(
            &client,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        set_property32(
            &client,
            root,
            atoms.client_list,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        set_cardinal(
            &client,
            root,
            intern(&client, "_GTK_WORKAREAS_D0").expect("intern GTK desktop 0"),
            &[-500_i32 as u32, 50, 400, 600, 0, 50, 400, 600],
        );
        let system = X11WindowSystem {
            connection,
            root,
            atoms,
            trigger_keycode: 0,
            grabbed_keys: Mutex::new(Vec::new()),
        };
        let service = crate::application::ApplicationService::new(
            system,
            crate::platforms::linux::autostart::XdgAutostart::from_parts(
                std::env::temp_dir().join("wcenter-x11-test-autostart.desktop"),
                std::env::current_exe().expect("current test executable"),
            ),
        );
        let response = service.trigger().expect("oversized Trigger succeeds");
        let crate::application::Response::Centered(Some(outcome)) = response else {
            panic!("oversized eligible window must produce a Centered response");
        };
        assert_eq!(outcome.original.width, 700);
        assert_eq!(outcome.original.height, 1_200);
        assert_eq!(outcome.target.x, -150);
        assert_eq!(outcome.target.y, -250);
        assert_eq!(outcome.target.width, 700);
        assert_eq!(outcome.target.height, 1_200);
        assert_eq!(outcome.work_area.candidate.index, 1);
        assert_eq!(outcome.work_area_source, WorkAreaSource::GtkPerDesktop);
        assert_eq!(outcome.work_area.fallback, None);

        let message = receive_move_message(
            &client,
            window,
            service.window_system().atoms.move_resize_window,
        );
        assert_eq!(
            message.data.as_data32(),
            [
                0x0000_0f0a,
                (-150_i32) as u32,
                (-250_i32) as u32,
                700,
                1_200,
            ]
        );

        client
            .destroy_window(window)
            .expect("destroy window")
            .check()
            .expect("window destroyed");
    }

    #[test]
    #[ignore = "requires isolated Xvfb; run with WCENTER_TEST_DISPLAY"]
    fn isolated_x11_service_centers_weixin_kde_override_window_without_resizing() {
        let _serial = isolated_x11_test_lock();
        let (client, screen_number) = connect_isolated_x11();
        let (connection, _) = connect_isolated_x11();
        let root = client.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&client).expect("intern EWMH atoms");
        set_minimal_ewmh_root(&client, root, &atoms);
        let window = make_managed_normal_window(&client, root, &atoms, 466, 93, 500, 300);
        let kde_override = intern(&client, "_KDE_NET_WM_WINDOW_TYPE_OVERRIDE")
            .expect("intern KDE override window type");
        client
            .change_property8(
                x11rb::protocol::xproto::PropMode::REPLACE,
                window,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                b"wechat\0Wechat\0",
            )
            .expect("set Weixin WM_CLASS")
            .check()
            .expect("Weixin WM_CLASS accepted");
        set_property32(
            &client,
            window,
            atoms.window_type,
            AtomEnum::ATOM.into(),
            &[kde_override, atoms.normal],
        );
        set_property32(&client, window, atoms.state, AtomEnum::ATOM.into(), &[]);
        set_property32(
            &client,
            root,
            atoms.client_list,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        set_property32(
            &client,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        set_cardinal(&client, root, atoms.workarea, &[70, 27, 1_210, 997]);
        set_cardinal(
            &client,
            root,
            intern(&client, "_GTK_WORKAREAS_D0").expect("intern GTK desktop 0"),
            &[70, 27, 1_210, 997],
        );
        subscribe_to_root_move_messages(&client, root, true);
        client.sync().expect("publish Weixin fixture");
        let system = X11WindowSystem {
            connection,
            root,
            atoms,
            trigger_keycode: 0,
            grabbed_keys: Mutex::new(Vec::new()),
        };
        let service = crate::application::ApplicationService::new(
            system,
            crate::platforms::linux::autostart::XdgAutostart::from_parts(
                std::env::temp_dir().join("wcenter-x11-weixin-autostart.desktop"),
                std::env::current_exe().expect("current test executable"),
            ),
        );

        let crate::application::Response::Centered(Some(outcome)) =
            service.trigger().expect("Weixin Trigger succeeds")
        else {
            panic!("NORMAL plus KDE override with MOVE must center");
        };
        assert_eq!(
            outcome.target,
            Rect {
                x: 425,
                y: 375,
                width: 500,
                height: 300,
            }
        );

        let move_message = receive_move_message(
            &client,
            window,
            service.window_system().atoms.move_resize_window,
        );
        assert_eq!(
            move_message.data.as_data32(),
            [0x0000_0f0a, 425, 375, 500, 300]
        );
        client.sync().expect("synchronize move delivery");
        let size = client
            .get_geometry(window)
            .expect("read Weixin size")
            .reply()
            .expect("Weixin size reply");
        assert_eq!((size.width, size.height), (500, 300));

        client
            .destroy_window(window)
            .expect("destroy Weixin fixture")
            .check()
            .expect("Weixin fixture destroyed");
    }

    #[test]
    #[ignore = "requires isolated Xvfb; run with WCENTER_TEST_DISPLAY"]
    fn isolated_x11_kde_override_without_normal_is_non_normal() {
        let _serial = isolated_x11_test_lock();
        let (client, screen_number) = connect_isolated_x11();
        let (connection, _) = connect_isolated_x11();
        let root = client.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&client).expect("intern EWMH atoms");
        set_minimal_ewmh_root(&client, root, &atoms);
        let window = make_managed_normal_window(&client, root, &atoms, 20, 30, 300, 200);
        let kde_override = intern(&client, "_KDE_NET_WM_WINDOW_TYPE_OVERRIDE")
            .expect("intern KDE override window type");
        set_property32(
            &client,
            window,
            atoms.window_type,
            AtomEnum::ATOM.into(),
            &[kde_override],
        );
        set_property32(
            &client,
            root,
            atoms.client_list,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        set_property32(
            &client,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        client.sync().expect("publish KDE override fixture");
        let system = X11WindowSystem {
            connection,
            root,
            atoms,
            trigger_keycode: 0,
            grabbed_keys: Mutex::new(Vec::new()),
        };

        assert_eq!(
            system
                .snapshot_current_window()
                .expect("override snapshot")
                .expect("window")
                .eligibility,
            Eligibility::Ineligible(SkipReason::NonNormalType)
        );

        client
            .destroy_window(window)
            .expect("destroy KDE override fixture")
            .check()
            .expect("KDE override fixture destroyed");
    }

    #[test]
    #[ignore = "requires isolated Xvfb; run with WCENTER_TEST_DISPLAY"]
    fn isolated_x11_eligibility_rejects_special_states_types_and_non_movable_windows() {
        let _serial = isolated_x11_test_lock();
        let (client, screen_number) = connect_isolated_x11();
        let (connection, _) = connect_isolated_x11();
        let root = client.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&client).expect("intern EWMH atoms");
        set_minimal_ewmh_root(&client, root, &atoms);
        let window = make_managed_normal_window(&client, root, &atoms, 20, 30, 300, 200);
        set_property32(
            &client,
            root,
            atoms.client_list,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        set_property32(
            &client,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[window],
        );

        let system = X11WindowSystem {
            connection,
            root,
            atoms,
            trigger_keycode: 0,
            grabbed_keys: Mutex::new(Vec::new()),
        };
        assert_eq!(
            system
                .snapshot_current_window()
                .expect("eligible snapshot")
                .expect("window")
                .eligibility,
            Eligibility::Eligible
        );
        let kde_override = intern(&client, "_KDE_NET_WM_WINDOW_TYPE_OVERRIDE")
            .expect("intern KDE override window type");
        set_property32(
            &client,
            window,
            system.atoms.window_type,
            AtomEnum::ATOM.into(),
            &[system.atoms.normal, kde_override],
        );
        assert_eq!(
            system
                .snapshot_current_window()
                .expect("normal plus override snapshot")
                .expect("window")
                .eligibility,
            Eligibility::Eligible
        );
        set_property32(
            &client,
            window,
            system.atoms.allowed_actions,
            AtomEnum::ATOM.into(),
            &[],
        );
        assert_eq!(
            system
                .snapshot_current_window()
                .expect("normal plus override without MOVE snapshot")
                .expect("window")
                .eligibility,
            Eligibility::Ineligible(SkipReason::MoveNotAllowed)
        );
        set_property32(
            &client,
            window,
            system.atoms.allowed_actions,
            AtomEnum::ATOM.into(),
            &[system.atoms.move_action],
        );
        client
            .delete_property(window, system.atoms.window_type)
            .expect("remove window type")
            .check()
            .expect("window type removed");
        assert_eq!(
            system
                .snapshot_current_window()
                .expect("untyped normal snapshot")
                .expect("window")
                .eligibility,
            Eligibility::Eligible
        );
        set_property32(
            &client,
            window,
            system.atoms.window_type,
            AtomEnum::ATOM.into(),
            &[system.atoms.normal],
        );
        set_property32(
            &client,
            window,
            system.atoms.allowed_actions,
            AtomEnum::ATOM.into(),
            &[],
        );
        assert_eq!(
            system
                .snapshot_current_window()
                .expect("non-movable normal snapshot")
                .expect("window")
                .eligibility,
            Eligibility::Ineligible(SkipReason::MoveNotAllowed)
        );
        set_property32(
            &client,
            window,
            system.atoms.allowed_actions,
            AtomEnum::ATOM.into(),
            &[system.atoms.move_action],
        );

        client
            .destroy_window(window)
            .expect("destroy window")
            .check()
            .expect("window destroyed");
        client.sync().expect("synchronize window destruction");
        let error = system
            .snapshot_current_window()
            .expect_err("attribute lookup for a vanished window must not look like NotMapped");
        assert!(
            error.to_string().contains("X11"),
            "X11 query failure must retain its concrete error: {error}"
        );

        let window = make_managed_normal_window(&client, root, &atoms, 20, 30, 300, 200);
        set_property32(
            &client,
            root,
            system.atoms.client_list,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        set_property32(
            &client,
            root,
            system.atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[window],
        );

        for (property, values, expected) in [
            (
                system.atoms.state,
                vec![system.atoms.hidden],
                SkipReason::Hidden,
            ),
            (
                system.atoms.state,
                vec![system.atoms.maximized_horz],
                SkipReason::Maximized,
            ),
            (
                system.atoms.state,
                vec![system.atoms.maximized_vert],
                SkipReason::Maximized,
            ),
            (
                system.atoms.state,
                vec![system.atoms.fullscreen],
                SkipReason::Fullscreen,
            ),
            (
                system.atoms.window_type,
                vec![system.atoms.dialog],
                SkipReason::Dialog,
            ),
            (
                system.atoms.window_type,
                vec![
                    system.atoms.normal,
                    intern(&client, "_KDE_NET_WM_WINDOW_TYPE_OVERRIDE")
                        .expect("intern KDE override window type"),
                    system.atoms.dialog,
                ],
                SkipReason::Dialog,
            ),
            (
                system.atoms.window_type,
                vec![system.atoms.desktop],
                SkipReason::Desktop,
            ),
            (
                system.atoms.window_type,
                vec![system.atoms.dock],
                SkipReason::Dock,
            ),
            (
                system.atoms.window_type,
                vec![
                    system.atoms.normal,
                    intern(&client, "_WCENTER_TEST_UNKNOWN_WINDOW_TYPE")
                        .expect("intern unknown window type"),
                ],
                SkipReason::NonNormalType,
            ),
            (
                system.atoms.allowed_actions,
                vec![],
                SkipReason::MoveNotAllowed,
            ),
        ] {
            if property == system.atoms.window_type {
                set_property32(
                    &client,
                    window,
                    system.atoms.state,
                    AtomEnum::ATOM.into(),
                    &[],
                );
            }
            if property == system.atoms.allowed_actions {
                set_property32(
                    &client,
                    window,
                    system.atoms.window_type,
                    AtomEnum::ATOM.into(),
                    &[system.atoms.normal],
                );
            }
            set_property32(&client, window, property, AtomEnum::ATOM.into(), &values);
            assert_eq!(
                system
                    .snapshot_current_window()
                    .expect("ineligible snapshot")
                    .expect("window")
                    .eligibility,
                Eligibility::Ineligible(expected)
            );
        }
        for (window_type, expected) in system.atoms.special_window_types() {
            set_property32(
                &client,
                window,
                system.atoms.state,
                AtomEnum::ATOM.into(),
                &[],
            );
            set_property32(
                &client,
                window,
                system.atoms.window_type,
                AtomEnum::ATOM.into(),
                &[system.atoms.normal, kde_override, window_type],
            );
            set_property32(
                &client,
                window,
                system.atoms.allowed_actions,
                AtomEnum::ATOM.into(),
                &[system.atoms.move_action],
            );
            assert_eq!(
                system
                    .snapshot_current_window()
                    .expect("known prohibited combination snapshot")
                    .expect("window")
                    .eligibility,
                Eligibility::Ineligible(expected)
            );
        }
        set_property32(
            &client,
            window,
            system.atoms.state,
            AtomEnum::ATOM.into(),
            &[],
        );
        set_property32(
            &client,
            window,
            system.atoms.window_type,
            AtomEnum::ATOM.into(),
            &[system.atoms.dock],
        );
        set_property32(
            &client,
            window,
            system.atoms.allowed_actions,
            AtomEnum::ATOM.into(),
            &[system.atoms.move_action],
        );
        assert_eq!(
            system
                .snapshot_current_window()
                .expect("special window snapshot")
                .expect("window")
                .eligibility,
            Eligibility::Ineligible(SkipReason::Dock)
        );

        set_property32(
            &client,
            window,
            system.atoms.window_type,
            AtomEnum::ATOM.into(),
            &[system.atoms.normal],
        );
        client
            .unmap_window(window)
            .expect("unmap window")
            .check()
            .expect("window unmapped");
        client.sync().expect("synchronize unmap");
        assert_eq!(
            system
                .snapshot_current_window()
                .expect("unmapped snapshot")
                .expect("window")
                .eligibility,
            Eligibility::Ineligible(SkipReason::NotMapped)
        );

        set_property32(
            &client,
            root,
            system.atoms.client_list,
            AtomEnum::WINDOW.into(),
            &[],
        );
        assert_eq!(
            system
                .snapshot_current_window()
                .expect("unmanaged snapshot")
                .expect("window")
                .eligibility,
            Eligibility::Ineligible(SkipReason::NotInClientList)
        );

        client
            .destroy_window(window)
            .expect("destroy window")
            .check()
            .expect("window destroyed");
    }

    #[test]
    #[ignore = "requires isolated Xvfb; run with WCENTER_TEST_DISPLAY"]
    fn isolated_x11_move_preserves_client_size_and_converts_outer_target_to_client_coordinates() {
        let _serial = isolated_x11_test_lock();
        let (connection, screen_number) = connect_isolated_x11();
        let (client, _) = connect_isolated_x11();
        let root = connection.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&connection).expect("intern EWMH atoms");
        set_minimal_ewmh_root(&client, root, &atoms);
        let window = make_managed_normal_window(&client, root, &atoms, 50, 60, 500, 300);
        subscribe_to_root_move_messages(&client, root, true);
        set_property32(
            &client,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        set_property32(
            &client,
            root,
            atoms.client_list,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        set_cardinal(&client, window, atoms.net_frame_extents, &[10, 12, 20, 22]);

        let system = X11WindowSystem {
            connection,
            root,
            atoms,
            trigger_keycode: 0,
            grabbed_keys: Mutex::new(Vec::new()),
        };
        let snapshot = system
            .snapshot_current_window()
            .expect("no current window")
            .expect("window");
        assert_eq!(
            snapshot.outer_geometry,
            Rect {
                x: 40,
                y: 40,
                width: 522,
                height: 342,
            }
        );
        let target = crate::application::center(
            Rect {
                x: 100,
                y: 100,
                width: 1_000,
                height: 800,
            },
            snapshot.outer_geometry,
        );
        system
            .move_window_keep_size(
                window as usize,
                MoveTarget {
                    outer_x: target.x,
                    outer_y: target.y,
                    client_width: snapshot.client_geometry.width,
                    client_height: snapshot.client_geometry.height,
                    frame_extents: snapshot.frame_extents,
                },
            )
            .expect("send move message");
        system.connection.sync().expect("flush move message");
        let message = receive_move_message(&client, window, system.atoms.move_resize_window);
        assert_eq!(
            message.data.as_data32(),
            [0x0000_0f0a, 349_u32, 349_u32, 500_u32, 300_u32,]
        );

        client
            .destroy_window(window)
            .expect("destroy window")
            .check()
            .expect("window destroyed");
    }

    #[test]
    #[ignore = "requires isolated Xvfb; run with WCENTER_TEST_DISPLAY"]
    fn isolated_x11_acceptance_matrix_centers_and_skips_with_fresh_work_areas() {
        let _serial = isolated_x11_test_lock();
        let (client, screen_number) = connect_isolated_x11();
        let (connection, _) = connect_isolated_x11();
        let root = client.setup().roots[screen_number].root;
        let atoms = Atoms::intern(&client).expect("intern EWMH atoms");
        set_minimal_ewmh_root(&client, root, &atoms);

        subscribe_to_root_move_messages(&client, root, true);

        let normal = make_managed_normal_window(&client, root, &atoms, 100, 120, 400, 300);
        set_property32(
            &client,
            root,
            atoms.client_list,
            AtomEnum::WINDOW.into(),
            &[normal],
        );
        set_property32(
            &client,
            root,
            atoms.current_window,
            AtomEnum::WINDOW.into(),
            &[normal],
        );
        set_cardinal(&client, root, atoms.workarea, &[10, 20, 1_000, 800]);
        set_cardinal(
            &client,
            root,
            intern(&client, "_GTK_WORKAREAS_D0").expect("intern GTK desktop 0"),
            &[10, 20, 1_000, 800],
        );
        set_cardinal(&client, normal, atoms.net_frame_extents, &[10, 12, 20, 22]);

        let system = X11WindowSystem {
            connection,
            root,
            atoms,
            trigger_keycode: 0,
            grabbed_keys: Mutex::new(Vec::new()),
        };
        let service = crate::application::ApplicationService::new(
            system,
            crate::platforms::linux::autostart::XdgAutostart::from_parts(
                std::env::temp_dir().join("wcenter-x11-acceptance-autostart.desktop"),
                std::env::current_exe().expect("current test executable"),
            ),
        );

        let crate::application::Response::Centered(Some(outcome)) =
            service.trigger().expect("normal Trigger succeeds")
        else {
            panic!("normal eligible window must center");
        };
        assert_eq!(
            outcome.original,
            Rect {
                x: 90,
                y: 100,
                width: 422,
                height: 342
            }
        );
        assert_eq!(
            outcome.target,
            Rect {
                x: 299,
                y: 249,
                width: 422,
                height: 342
            }
        );
        assert_eq!(
            outcome.target.center().x - outcome.work_area.candidate.rect.center().x,
            0
        );
        assert_eq!(
            outcome.target.center().y - outcome.work_area.candidate.rect.center().y,
            0
        );
        let move_message = receive_move_message(
            &client,
            normal,
            service.window_system().atoms.move_resize_window,
        );
        assert_eq!(
            move_message.data.as_data32(),
            [0x0000_0f0a, 309, 269, 400, 300]
        );

        for (state, expected) in [
            (
                service.window_system().atoms.maximized_horz,
                SkipReason::Maximized,
            ),
            (
                service.window_system().atoms.fullscreen,
                SkipReason::Fullscreen,
            ),
            (service.window_system().atoms.hidden, SkipReason::Hidden),
        ] {
            set_property32(
                &client,
                normal,
                atoms.state,
                AtomEnum::ATOM.into(),
                &[state],
            );
            assert_eq!(
                service
                    .trigger()
                    .expect("ineligible Trigger is a successful skip"),
                crate::application::Response::Skipped(
                    crate::application::TriggerSkip::IneligibleWindow {
                        window: normal as usize,
                        reason: expected,
                    }
                )
            );
        }
        set_property32(&client, normal, atoms.state, AtomEnum::ATOM.into(), &[]);

        for (window_type, expected) in [
            (atoms.desktop, SkipReason::Desktop),
            (atoms.dock, SkipReason::Dock),
            (atoms.dialog, SkipReason::Dialog),
        ] {
            set_property32(
                &client,
                normal,
                atoms.window_type,
                AtomEnum::ATOM.into(),
                &[window_type],
            );
            assert_eq!(
                service
                    .trigger()
                    .expect("special window is a successful skip"),
                crate::application::Response::Skipped(
                    crate::application::TriggerSkip::IneligibleWindow {
                        window: normal as usize,
                        reason: expected,
                    }
                )
            );
        }
        set_property32(
            &client,
            normal,
            atoms.window_type,
            AtomEnum::ATOM.into(),
            &[atoms.normal],
        );

        set_property32(
            &client,
            normal,
            atoms.net_frame_extents,
            AtomEnum::CARDINAL.into(),
            &[],
        );
        let crate::application::Response::Centered(Some(client_fallback)) = service
            .trigger()
            .expect("client geometry fallback succeeds")
        else {
            panic!("window without frame extents must center using client geometry");
        };
        assert_eq!(client_fallback.original.width, 400);
        assert_eq!(client_fallback.original.height, 300);
        let client_move = receive_move_message(
            &client,
            normal,
            service.window_system().atoms.move_resize_window,
        );
        assert_eq!(
            client_move.data.as_data32(),
            [0x0000_0f0a, 310, 270, 400, 300]
        );

        client
            .configure_window(
                normal,
                &x11rb::protocol::xproto::ConfigureWindowAux::new()
                    .width(1_200)
                    .height(1_100),
            )
            .expect("enlarge window")
            .check()
            .expect("window resized");
        client.sync().expect("synchronize oversized window");
        let crate::application::Response::Centered(Some(oversized)) =
            service.trigger().expect("oversized Trigger succeeds")
        else {
            panic!("oversized eligible window must center");
        };
        assert_eq!(oversized.target.x, -90);
        assert_eq!(oversized.target.y, -130);
        assert_eq!(oversized.target.width, 1_200);
        assert_eq!(oversized.target.height, 1_100);
        let oversized_move = receive_move_message(
            &client,
            normal,
            service.window_system().atoms.move_resize_window,
        );
        assert_eq!(
            oversized_move.data.as_data32(),
            [
                0x0000_0f0a,
                (-90_i32) as u32,
                (-130_i32) as u32,
                1_200,
                1_100,
            ]
        );

        client
            .configure_window(
                normal,
                &x11rb::protocol::xproto::ConfigureWindowAux::new()
                    .width(400)
                    .height(300),
            )
            .expect("restore normal window size")
            .check()
            .expect("normal size restored");
        set_cardinal(
            &client,
            root,
            intern(&client, "_GTK_WORKAREAS_D0").expect("intern GTK desktop 0"),
            &[-600_i32 as u32, 10, 600, 500],
        );
        set_cardinal(
            &client,
            root,
            atoms.workarea,
            &[-600_i32 as u32, 10, 600, 500],
        );
        client.sync().expect("publish changed Work area");
        let crate::application::Response::Centered(Some(changed)) = service
            .trigger()
            .expect("changed Work area Trigger succeeds")
        else {
            panic!("changed Work area must still center");
        };
        assert_eq!(
            changed.work_area.candidate.rect,
            Rect {
                x: -600,
                y: 10,
                width: 600,
                height: 500,
            }
        );
        assert_eq!(
            changed.target,
            Rect {
                x: -500,
                y: 110,
                width: 400,
                height: 300,
            }
        );

        set_cardinal(&client, root, atoms.current_desktop, &[1]);
        set_cardinal(&client, root, atoms.number_of_desktops, &[2]);
        set_cardinal(
            &client,
            root,
            intern(&client, "_GTK_WORKAREAS_D1").expect("intern GTK desktop 1"),
            &[2_000, 100, 800, 600],
        );
        let crate::application::Response::Centered(Some(next_desktop)) =
            service.trigger().expect("desktop switch Trigger succeeds")
        else {
            panic!("changed desktop must be read by the next Trigger");
        };
        assert_eq!(
            next_desktop.work_area.candidate.rect,
            Rect {
                x: 2_000,
                y: 100,
                width: 800,
                height: 600,
            }
        );
        assert_eq!(next_desktop.target.x, 2_200);
        assert_eq!(next_desktop.target.y, 250);

        client
            .destroy_window(normal)
            .expect("destroy acceptance window")
            .check()
            .expect("acceptance window destroyed");
    }

    fn property_reply(
        type_: Atom,
        format: u8,
        bytes_after: u32,
        value_len: u32,
        value: Vec<u8>,
    ) -> x11rb::protocol::xproto::GetPropertyReply {
        x11rb::protocol::xproto::GetPropertyReply {
            format,
            sequence: 0,
            length: value_len,
            type_,
            bytes_after,
            value_len,
            value,
        }
    }

    fn u32_values_bytes(values: &[u32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect()
    }

    fn set_cardinal(connection: &RustConnection, window: Window, property: Atom, values: &[u32]) {
        set_property32(
            connection,
            window,
            property,
            AtomEnum::CARDINAL.into(),
            values,
        );
    }

    fn set_property32(
        connection: &RustConnection,
        window: Window,
        property: Atom,
        type_: Atom,
        values: &[u32],
    ) {
        connection
            .change_property32(
                x11rb::protocol::xproto::PropMode::REPLACE,
                window,
                property,
                type_,
                values,
            )
            .expect("set property")
            .check()
            .expect("property accepted");
    }

    fn read_property(connection: &RustConnection, window: Window, property: Atom) -> Vec<u32> {
        let reply = connection
            .get_property(false, window, property, AtomEnum::ANY, 0, u32::MAX)
            .expect("read property")
            .reply()
            .expect("property reply");
        if reply.type_ == AtomEnum::NONE.into() {
            return Vec::new();
        }
        decode_property_u32(&reply, reply.type_).expect("decode property")
    }

    fn make_window(connection: &RustConnection, root: Window) -> Window {
        let window = connection.generate_id().expect("generate window");
        connection
            .create_window(
                COPY_DEPTH_FROM_PARENT,
                window,
                root,
                0,
                0,
                100,
                100,
                0,
                x11rb::protocol::xproto::WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new(),
            )
            .expect("create window")
            .check()
            .expect("window accepted");
        window
    }

    fn make_managed_normal_window(
        connection: &RustConnection,
        root: Window,
        atoms: &Atoms,
        x: i16,
        y: i16,
        width: u16,
        height: u16,
    ) -> Window {
        let window = connection.generate_id().expect("generate window");
        let class_name = b"wcenter\0Wcenter\0";
        connection
            .create_window(
                COPY_DEPTH_FROM_PARENT,
                window,
                root,
                x,
                y,
                width,
                height,
                0,
                x11rb::protocol::xproto::WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
            )
            .expect("create managed window")
            .check()
            .expect("managed window accepted");
        set_property32(
            connection,
            window,
            atoms.window_type,
            AtomEnum::ATOM.into(),
            &[atoms.normal],
        );
        set_property32(
            connection,
            window,
            atoms.allowed_actions,
            AtomEnum::ATOM.into(),
            &[atoms.move_action],
        );
        connection
            .change_property8(
                x11rb::protocol::xproto::PropMode::REPLACE,
                window,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                class_name,
            )
            .expect("set WM_CLASS")
            .check()
            .expect("WM_CLASS accepted");
        connection
            .map_window(window)
            .expect("map managed window")
            .check()
            .expect("managed window mapped");
        connection
            .sync()
            .expect("synchronize managed window creation");
        window
    }

    fn receive_move_message(
        connection: &RustConnection,
        window: Window,
        move_atom: Atom,
    ) -> ClientMessageEvent {
        connection.sync().expect("synchronize move event delivery");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            while let Some(event) = connection.poll_for_event().expect("poll X11 events") {
                if let Event::ClientMessage(event) = event {
                    if event.window == window && event.type_ == move_atom {
                        return event;
                    }
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for the move ClientMessage"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn move_request_preserves_the_existing_window_size() {
        assert_eq!(move_resize_flags(), 0x0000_0f0a);
    }

    #[test]
    fn move_request_converts_outer_frame_target_to_static_client_coordinates() {
        let event = move_resize_event(
            0x1234_5678,
            0x9abc_def0,
            MoveTarget {
                outer_x: -73,
                outer_y: 41,
                client_width: 500,
                client_height: 300,
                frame_extents: FrameExtents {
                    left: 10,
                    right: 12,
                    top: 20,
                    bottom: 22,
                },
            },
        );

        assert_eq!(event.format, 32);
        assert_eq!(event.window, 0x1234_5678);
        assert_eq!(event.type_, 0x9abc_def0);
        assert_eq!(
            event.data.as_data32(),
            [0x0000_0f0a, (-63_i32) as u32, 61, 500, 300,]
        );
    }

    #[test]
    fn maximized_and_fullscreen_states_are_ineligible() {
        let maximized_horz = 1;
        let maximized_vert = 2;
        let fullscreen = 3;
        assert_eq!(
            prohibited_state(
                &[maximized_horz],
                maximized_horz,
                maximized_vert,
                fullscreen,
            ),
            Some(SkipReason::Maximized)
        );
        assert_eq!(
            prohibited_state(&[fullscreen], maximized_horz, maximized_vert, fullscreen,),
            Some(SkipReason::Fullscreen)
        );
        assert_eq!(
            prohibited_state(&[9], maximized_horz, maximized_vert, fullscreen,),
            None
        );
    }

    #[test]
    #[ignore = "requires an uncontended live X11 DISPLAY and mutates root-window grabs"]
    fn real_second_grab_reports_the_fixed_shortcut_conflict() {
        let (first, screen) =
            x11rb::connect(None).expect("manual X11 grab probe requires a connected DISPLAY");
        let root = first.setup().roots[screen].root;
        let keycode = 54;
        for modifiers in trigger_modifiers() {
            first
                .grab_key(
                    true,
                    root,
                    modifiers,
                    keycode,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                )
                .expect("first grab request")
                .check()
                .expect("first grab must be accepted");
        }
        first
            .get_input_focus()
            .expect("first roundtrip request")
            .reply()
            .expect("first roundtrip must complete");
        let (second, _) = x11rb::connect(None)
            .expect("manual X11 grab probe requires a second DISPLAY connection");
        let error = match second
            .grab_key(
                true,
                root,
                trigger_modifiers()[0],
                keycode,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )
            .expect("second grab request")
            .check()
        {
            Ok(()) => {
                for modifiers in trigger_modifiers() {
                    if let Ok(cookie) = first.ungrab_key(keycode, root, modifiers) {
                        let _ = cookie.check();
                    }
                }
                let _ = first.flush();
                panic!("second grab unexpectedly succeeded");
            }
            Err(error) => error,
        };

        if let Ok(cookie) = second.ungrab_key(keycode, root, trigger_modifiers()[0]) {
            let _ = cookie.check();
        }
        let _ = second.flush();
        if let Ok(cookie) = second.get_input_focus() {
            let _ = cookie.reply();
        }
        assert!(matches!(
            error,
            x11rb::errors::ReplyError::X11Error(details)
                if details.error_kind == x11rb::protocol::ErrorKind::Access
        ));
        for modifiers in trigger_modifiers() {
            if let Ok(cookie) = first.ungrab_key(keycode, root, modifiers) {
                let _ = cookie.check();
            }
        }
        let _ = first.flush();
    }

    #[test]
    fn bad_access_maps_to_the_shortcut_specific_startup_error() {
        let error = x11rb::errors::ReplyError::X11Error(x11rb::x11_utils::X11Error {
            error_kind: x11rb::protocol::ErrorKind::Access,
            error_code: 10,
            sequence: 0,
            bad_value: 0,
            minor_opcode: 0,
            major_opcode: 33,
            extension_name: None,
            request_name: Some("GrabKey"),
        });

        assert_eq!(
            classify_grab_error(&error).to_string(),
            "failed to register Ctrl+Alt+C (the shortcut may already be in use)"
        );
    }
}
