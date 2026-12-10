//! X11 and EWMH platform adapter.

use std::collections::HashSet;
use std::sync::Mutex;

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageData, ClientMessageEvent, ConnectionExt as _, EventMask, GrabMode,
    Keycode, MapState, ModMask, Window,
};
use x11rb::rust_connection::RustConnection;

use crate::application::Rect;
use crate::system::{ActiveWindow, MoveTarget, SystemError, WindowSystem};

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
        SystemError::X11(value.to_string())
    }
}

pub fn log_trigger_processing_error(error: &X11Error, sink: &crate::logging::DiagnosticSink) {
    sink(&format!("trigger processing failed: {error}"));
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
    active_window: Atom,
    workarea: Atom,
    move_resize_window: Atom,
    client_list: Atom,
    window_type: Atom,
    normal: Atom,
    dialog: Atom,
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

    fn read_property_u32(&self, window: Window, property: Atom) -> Result<Vec<u32>, X11Error> {
        self.read_property_u32_as(window, property, AtomEnum::ANY.into())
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
        decode_property_u32(&reply, AtomEnum::ANY.into())
    }

    fn read_property_u32_as(
        &self,
        window: Window,
        property: Atom,
        expected_type: Atom,
    ) -> Result<Vec<u32>, X11Error> {
        let reply = self
            .connection
            .get_property(false, window, property, AtomEnum::ANY, 0, u32::MAX)?
            .reply()?;
        decode_property_u32(&reply, expected_type)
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

    fn active_window_id(&self) -> Result<Option<Window>, X11Error> {
        let id = self
            .read_optional_property_u32(self.root, self.atoms.active_window)?
            .first()
            .copied()
            .unwrap_or(0);
        Ok((id != 0).then_some(id))
    }

    fn client_list_contains(&self, window: Window) -> Result<bool, X11Error> {
        Ok(self
            .read_property_u32(self.root, self.atoms.client_list)?
            .contains(&window))
    }

    fn is_mapped(&self, window: Window) -> bool {
        self.connection
            .get_window_attributes(window)
            .map(|cookie| cookie.reply())
            .ok()
            .and_then(Result::ok)
            .is_some_and(|reply| reply.map_state == MapState::VIEWABLE)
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

    fn outer_geometry(&self, window: Window, client: Rect) -> Result<Rect, X11Error> {
        let mut extents = self.read_optional_property_u32(window, self.atoms.net_frame_extents)?;
        if extents.len() != 4 {
            extents = self.read_optional_property_u32(window, self.atoms.gtk_frame_extents)?;
        }
        if extents.len() != 4 {
            return Ok(client);
        }
        let width = u64::from(client.width)
            .saturating_add(u64::from(extents[0]))
            .saturating_add(u64::from(extents[1]));
        let height = u64::from(client.height)
            .saturating_add(u64::from(extents[2]))
            .saturating_add(u64::from(extents[3]));
        Ok(Rect {
            x: client.x.saturating_sub(extents[0] as i32),
            y: client.y.saturating_sub(extents[2] as i32),
            width: u32::try_from(width).unwrap_or(u32::MAX),
            height: u32::try_from(height).unwrap_or(u32::MAX),
        })
    }

    fn eligible(&self, window: Window) -> Result<bool, X11Error> {
        let managed = self.client_list_contains(window)?;
        if !managed || !self.is_mapped(window) {
            return Ok(false);
        }
        if self.has_atom(window, self.atoms.state, self.atoms.hidden)? {
            return Ok(false);
        }
        let states = self.read_optional_property_u32(window, self.atoms.state)?;
        if has_prohibited_state(
            &states,
            self.atoms.maximized_horz,
            self.atoms.maximized_vert,
            self.atoms.fullscreen,
        ) {
            return Ok(false);
        }
        let types = self.read_optional_property_u32(window, self.atoms.window_type)?;
        let types = effective_window_types(
            &types,
            managed,
            self.is_window_transient(window)?,
            self.atoms.dialog,
        );
        if types
            .iter()
            .any(|window_type| is_prohibited_window_type(*window_type, self.atoms.normal))
        {
            return Ok(false);
        }
        self.has_atom(window, self.atoms.allowed_actions, self.atoms.move_action)
    }
}

impl WindowSystem for X11WindowSystem {
    fn snapshot_active_window(&self) -> Result<Option<ActiveWindow>, SystemError> {
        let Some(window) = self.active_window_id()? else {
            return Ok(None);
        };
        let eligible = self.eligible(window)?;
        let client = self.client_geometry(window)?;
        let outer = self.outer_geometry(window, client)?;
        Ok(Some(ActiveWindow {
            window,
            eligible,
            client_geometry: client,
            outer_geometry: outer,
        }))
    }

    fn current_work_area(&self) -> Result<Rect, SystemError> {
        self.work_area_for_current_desktop()
            .map_err(SystemError::from)
    }

    fn move_window_keep_size(&self, window: Window, target: MoveTarget) -> Result<(), SystemError> {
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
    fn work_area_for_current_desktop(&self) -> Result<Rect, X11Error> {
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
        let (gtk_property_exists, gtk_values) = match gtk_values {
            Ok(Some(values)) => (true, values),
            Ok(None) | Err(_) => (false, Vec::new()),
        };
        let valid_gtk_area = parse_work_area(&gtk_values);
        match choose_work_area_source(&gtk_values, gtk_property_exists && valid_gtk_area.is_some())
        {
            WorkAreaSource::Gtk(area) => return Ok(area),
            WorkAreaSource::Net => {}
        }

        let values = self.read_nonempty_property_u32_as(
            self.root,
            self.atoms.workarea,
            AtomEnum::CARDINAL.into(),
        )?;
        net_work_area(&values, desktop).map_err(X11Error::Operation)
    }
}

impl Atoms {
    fn intern(connection: &RustConnection) -> Result<Self, X11Error> {
        Ok(Self {
            active_window: intern(connection, NET_ACTIVE_WINDOW)?,
            workarea: intern(connection, NET_WORKAREA)?,
            move_resize_window: intern(connection, NET_MOVERESIZE_WINDOW)?,
            client_list: intern(connection, NET_CLIENT_LIST)?,
            window_type: intern(connection, NET_WM_WINDOW_TYPE)?,
            normal: intern(connection, NET_WM_WINDOW_TYPE_NORMAL)?,
            dialog: intern(connection, NET_WM_WINDOW_TYPE_DIALOG)?,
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
            (self.active_window, NET_ACTIVE_WINDOW),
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
                self.active_window,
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

fn has_prohibited_state(
    states: &[u32],
    maximized_horz: Atom,
    maximized_vert: Atom,
    fullscreen: Atom,
) -> bool {
    states
        .iter()
        .any(|state| [maximized_horz, maximized_vert, fullscreen].contains(state))
}

fn is_prohibited_window_type(window_type: u32, normal: Atom) -> bool {
    window_type != 0 && window_type != normal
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WorkAreaSource {
    Gtk(Rect),
    Net,
}

fn choose_work_area_source(gtk_values: &[u32], has_gtk_property: bool) -> WorkAreaSource {
    match (has_gtk_property, parse_work_area(gtk_values)) {
        (true, Some(area)) if area.width > 0 && area.height > 0 => WorkAreaSource::Gtk(area),
        _ => WorkAreaSource::Net,
    }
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
    // Bits 8-11 request x, y, width and height. StaticGravity makes x/y
    // refer to the outer frame, matching the centering target coordinates.
    let gravity: u32 = x11rb::protocol::xproto::Gravity::STATIC.into();
    (0b1111u32 << 8) | gravity
}

fn move_resize_event(window: Window, atom: Atom, target: MoveTarget) -> ClientMessageEvent {
    ClientMessageEvent::new(
        32,
        window,
        atom,
        ClientMessageData::from([
            move_resize_flags(),
            target.outer_x as u32,
            target.outer_y as u32,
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
        assert_eq!(choose_work_area_source(&[], false), WorkAreaSource::Net);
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
            choose_work_area_source(&[0, 0, 1920], true),
            WorkAreaSource::Net
        );
        assert_eq!(
            choose_work_area_source(&[0, 0, 1920, 1080], true),
            WorkAreaSource::Gtk(Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            })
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
        assert!(types.iter().any(|ty| is_prohibited_window_type(*ty, 8)));
    }

    #[test]
    fn transient_window_with_explicit_normal_type_stays_normal() {
        let types = effective_window_types(&[8], true, true, 7);
        assert_eq!(types, vec![8]);
        assert!(!types.iter().any(|ty| is_prohibited_window_type(*ty, 8)));
    }

    #[test]
    fn non_normal_window_types_are_prohibited() {
        let desktop = 9;
        assert!(is_prohibited_window_type(desktop, 8));
        assert!(!is_prohibited_window_type(0, 8));
    }

    #[test]
    #[ignore = "mutates X11 root properties; run serially on isolated Xvfb"]
    fn isolated_x11_workarea_validation_and_transient_dialog_classification() {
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
                    atoms.active_window,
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
            atoms.active_window,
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
        assert!(
            types
                .iter()
                .any(|ty| is_prohibited_window_type(*ty, atoms.normal))
        );

        set_cardinal(&connection, root, atoms.current_desktop, &[1]);
        set_cardinal(&connection, root, atoms.number_of_desktops, &[2]);
        let system = X11WindowSystem {
            connection,
            root,
            atoms,
            trigger_keycode: 0,
            grabbed_keys: Mutex::new(Vec::new()),
        };
        let error = system
            .work_area_for_current_desktop()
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
                .work_area_for_current_desktop()
                .expect("desktop 1 work area"),
            Rect {
                x: 30,
                y: 40,
                width: 1700,
                height: 900,
            }
        );

        set_cardinal(
            &system.connection,
            system.root,
            intern(&system.connection, "_GTK_WORKAREAS_D1").expect("intern GTK work area"),
            &[30, 40, 1700, 900],
        );
        assert_eq!(
            system
                .work_area_for_current_desktop()
                .expect("desktop 1 GTK work area"),
            Rect {
                x: 30,
                y: 40,
                width: 1700,
                height: 900,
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
        assert!(system.work_area_for_current_desktop().is_err());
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
        assert!(system.work_area_for_current_desktop().is_err());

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
                atoms.active_window,
                atoms.workarea,
                atoms.move_resize_window,
            ],
        );
        set_property32(
            &connection,
            root,
            atoms.active_window,
            AtomEnum::WINDOW.into(),
            &[0],
        );
        set_cardinal(&connection, root, atoms.workarea, &[0, 0, 1920, 1080]);
        atoms
            .verify_mandatory(&connection, root)
            .expect("missing, zero, and malformed dynamic values remain ready");

        for (property, type_, values) in [
            (supported, AtomEnum::CARDINAL.into(), vec![0]),
            (atoms.active_window, AtomEnum::STRING.into(), vec![0]),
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
                atoms.active_window,
                atoms.workarea,
                atoms.move_resize_window,
            ],
        );
        set_cardinal(&connection, root, atoms.workarea, &[0, 0, 1920, 1080]);
        let active_window = make_window(&connection, root);
        set_property32(
            &connection,
            root,
            atoms.active_window,
            AtomEnum::WINDOW.into(),
            &[active_window],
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
            .destroy_window(active_window)
            .expect("destroy active window")
            .check()
            .expect("active window destroyed");
    }

    #[test]
    #[ignore = "mutates X11 root properties; run serially on isolated Xvfb"]
    fn isolated_x11_snapshot_reads_window_atom_and_cardinal_properties() {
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
                    atoms.active_window,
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
            atoms.active_window,
            AtomEnum::WINDOW.into(),
            &[window],
        );
        let active = read_property(&connection, root, atoms.active_window);
        assert_eq!(active, vec![window]);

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

    #[test]
    fn move_request_preserves_the_existing_window_size() {
        assert_eq!(move_resize_flags(), 0x0f0a);
    }

    #[test]
    fn move_request_uses_static_gravity_with_outer_frame_coordinates() {
        let event = move_resize_event(
            0x1234_5678,
            0x9abc_def0,
            MoveTarget {
                outer_x: -73,
                outer_y: 41,
                client_width: 500,
                client_height: 300,
            },
        );

        assert_eq!(event.format, 32);
        assert_eq!(event.window, 0x1234_5678);
        assert_eq!(event.type_, 0x9abc_def0);
        assert_eq!(
            event.data.as_data32(),
            [0x0f0a, (-73_i32) as u32, 41, 500, 300,]
        );
    }

    #[test]
    fn maximized_and_fullscreen_states_are_ineligible() {
        let maximized_horz = 1;
        let maximized_vert = 2;
        let fullscreen = 3;
        assert!(has_prohibited_state(
            &[maximized_horz],
            maximized_horz,
            maximized_vert,
            fullscreen,
        ));
        assert!(has_prohibited_state(
            &[fullscreen],
            maximized_horz,
            maximized_vert,
            fullscreen,
        ));
        assert!(!has_prohibited_state(
            &[9],
            maximized_horz,
            maximized_vert,
            fullscreen,
        ));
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
