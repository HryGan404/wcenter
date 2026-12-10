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
use crate::system::{ActiveWindow, SystemError, WindowSystem};

const NET_ACTIVE_WINDOW: &str = "_NET_ACTIVE_WINDOW";
const NET_WORKAREA: &str = "_NET_WORKAREA";
const NET_MOVERESIZE_WINDOW: &str = "_NET_MOVERESIZE_WINDOW";
const NET_CLIENT_LIST: &str = "_NET_CLIENT_LIST";
const NET_WM_WINDOW_TYPE: &str = "_NET_WM_WINDOW_TYPE";
const NET_WM_WINDOW_TYPE_NORMAL: &str = "_NET_WM_WINDOW_TYPE_NORMAL";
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

    pub fn is_trigger_key_press(&self, event: &Event) -> bool {
        let Event::KeyPress(event) = event else {
            return false;
        };
        let masks = trigger_modifier_masks();
        let state = u16::from(event.state);
        let trigger = event.detail == self.trigger_keycode && masks.contains(&state);
        if trigger {
            // #7 owns the isolated ReplayKeyboard experiment. Until accepted,
            // release this passive grab without replaying the key.
            let _ = self
                .connection
                .allow_events(x11rb::protocol::xproto::Allow::ASYNC_KEYBOARD, event.time);
        }
        trigger
    }

    pub fn connection(&self) -> &RustConnection {
        &self.connection
    }

    fn read_property_u32(&self, window: Window, property: Atom) -> Result<Vec<u32>, X11Error> {
        let reply = self
            .connection
            .get_property(false, window, property, AtomEnum::ANY, 0, u32::MAX)?
            .reply()?;
        if reply.format != 32 || reply.value.len() % 4 != 0 {
            return Ok(Vec::new());
        }
        Ok(reply
            .value
            .chunks_exact(4)
            .map(|bytes| u32::from_ne_bytes(bytes.try_into().expect("four-byte chunk")))
            .collect())
    }

    fn current_desktop(&self) -> Result<u32, X11Error> {
        Ok(self
            .read_property_u32(self.root, self.atoms.current_desktop)?
            .first()
            .copied()
            .unwrap_or(0))
    }

    fn active_window_id(&self) -> Result<Option<Window>, X11Error> {
        let id = self
            .read_property_u32(self.root, self.atoms.active_window)?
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
            .read_property_u32(window, property)?
            .contains(&required))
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
        let mut extents = self.read_property_u32(window, self.atoms.net_frame_extents)?;
        if extents.len() != 4 {
            extents = self.read_property_u32(window, self.atoms.gtk_frame_extents)?;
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
        if !self.client_list_contains(window)? || !self.is_mapped(window) {
            return Ok(false);
        }
        if self.has_atom(window, self.atoms.state, self.atoms.hidden)? {
            return Ok(false);
        }
        let states = self.read_property_u32(window, self.atoms.state)?;
        if has_prohibited_state(
            &states,
            self.atoms.maximized_horz,
            self.atoms.maximized_vert,
            self.atoms.fullscreen,
        ) {
            return Ok(false);
        }
        let types = self.read_property_u32(window, self.atoms.window_type)?;
        if types
            .iter()
            .any(|atom| *atom != 0 && *atom != self.atoms.normal)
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
        let geometry = self.outer_geometry(window, client)?;
        Ok(Some(ActiveWindow {
            window,
            eligible,
            geometry,
        }))
    }

    fn current_work_area(&self) -> Rect {
        let Ok(desktop) = self.current_desktop() else {
            return Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            };
        };
        self.current_work_area_for_desktop(desktop).unwrap_or(Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        })
    }

    fn move_window_keep_size(&self, window: Window, target: Rect) -> Result<(), SystemError> {
        let flags = move_resize_flags();
        let event = ClientMessageEvent::new(
            32,
            window,
            self.atoms.move_resize_window,
            ClientMessageData::from([
                flags,
                target.x as u32,
                target.y as u32,
                target.width,
                target.height,
            ]),
        );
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
    fn current_work_area_for_desktop(&self, desktop: u32) -> Option<Rect> {
        // The probe established _GTK_WORKAREAS_D<n>: CARDINAL[4] x,y,w,h.
        // Do not parse the bare _GTK_WORKAREAS property or infer another layout.
        let name = gtk_workarea_property_name(desktop);
        if let Ok(atom) = intern(&self.connection, &name) {
            if atom != 0 {
                if let Ok(values) = self.read_property_u32(self.root, atom) {
                    if let Some(area) = parse_work_area(&values) {
                        return Some(area);
                    }
                }
            }
        }

        let values = self
            .read_property_u32(self.root, self.atoms.workarea)
            .ok()?;
        let offset = desktop as usize * 4;
        values.get(offset..offset + 4).and_then(parse_work_area)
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
        })
    }

    fn verify_mandatory(&self, connection: &RustConnection, root: Window) -> Result<(), X11Error> {
        let supported_atom = intern(connection, "_NET_SUPPORTED")?;
        let supported = connection
            .get_property(false, root, supported_atom, AtomEnum::ATOM, 0, u32::MAX)?
            .reply()?;
        let supported: HashSet<u32> = supported
            .value
            .chunks_exact(4)
            .map(|bytes| u32::from_ne_bytes(bytes.try_into().expect("four-byte chunk")))
            .collect();
        for (atom, name) in [
            (self.active_window, NET_ACTIVE_WINDOW),
            (self.workarea, NET_WORKAREA),
            (self.move_resize_window, NET_MOVERESIZE_WINDOW),
        ] {
            if !supported.contains(&atom) {
                return Err(X11Error::MissingCapability(name));
            }
        }
        Ok(())
    }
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
    match values {
        [x, y, width, height] => Some(Rect {
            x: *x as i32,
            y: *y as i32,
            width: *width,
            height: *height,
        }),
        _ => None,
    }
}

fn gtk_workarea_property_name(desktop: u32) -> String {
    format!("_GTK_WORKAREAS_D{desktop}")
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

fn move_resize_flags() -> u32 {
    // x, y, width and height all use outer-frame semantics (bits 8-11).
    // Source indication 2 identifies a direct user action (bits 12-13).
    (0b1111u32 << 8) | (2u32 << 12)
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
    }

    #[test]
    fn move_request_preserves_the_existing_window_size() {
        assert_eq!(move_resize_flags(), 0x2f00);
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
