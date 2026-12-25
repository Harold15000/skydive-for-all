//! Wayland virtual mouse and keyboard (wlr-virtual-pointer and virtual-keyboard), on a single connection so the
//! compositor receives clicks and keys in the order they are sent. The pointer is moved to logical coordinates of the
//! bounding box of all monitors; the keyboard carries its own `keymap`, so it types the same regardless of the user's
//! distribution.

use std::sync::{Arc, Mutex};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_keyboard, wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1};
use wayland_protocols_wlr::virtual_pointer::v1::client::{zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1};

use super::capture::LinFrames;
use super::compositor::Compositor;
use super::keymap::{self, KEY_LEFTSHIFT, Keymap, SHIFT};
use super::shm::{Shm, dispatch_for};
use super::watch::UserWatch;
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::commands::KeyChord;
use crate::core::gate::{InputAction, InputSink};
use crate::core::geometry::{Point, Rect};
use crate::core::log::Log;
use crate::core::rejection::Rejection;
use crate::core::screens::outline;
use crate::keys::type_gap_ms;

/// After moving the pointer, before pressing: ensure the app sees the pointer over it.
const HOVER_MS: f64 = 8.0;
/// The maximum time to wait for the user to release the talk key before acting.
const MODIFIER_WAIT_MS: f64 = 1_000.0;
/// Evdev buttons.
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
/// The extension sent with each absolute position: this allows a sixteenth of a pixel.
const SUBPIXEL: f64 = 16.0;
/// How far the pointer stays from the outer edge of the screens, in logical pixels. The edges host 1 px strips for
/// LAN Mouse and similar tools: touching them moves the mouse and keyboard to another computer, and what the app
/// types goes there (Omarchy has one on the left edge).
const EDGE_MARGIN: f64 = 2.0;

/// The point, at least `EDGE_MARGIN` away from the edges of its monitor that have no other one beside them.
fn off_the_edge(p: Point, monitors: &[Rect]) -> Point {
    let within = |r: &Rect| Point { x: p.x.min(r.max_x() - 1.0).max(r.x), y: p.y.min(r.max_y() - 1.0).max(r.y) };
    let gap = |r: &Rect| (p.x - within(r).x).hypot(p.y - within(r).y);
    let nearest = || monitors.iter().min_by(|a, b| gap(a).total_cmp(&gap(b)));
    let Some(own) = monitors.iter().find(|m| m.contains(p)).or_else(nearest) else { return p };
    let (near, is_screen) = (within(own), |x: f64, y: f64| monitors.iter().any(|m| m.contains(Point { x, y })));
    let inside = |v: f64, start: f64, len: f64, is_before: bool, is_after: bool| {
        // The compositor gets a fraction of the whole desktop: right where two monitors meet, it can fall on the one before.
        let lo = start + if is_before { 0.5 } else { EDGE_MARGIN };
        let hi = start + len - 1.0 - if is_after { 0.0 } else { EDGE_MARGIN };
        if hi < lo { start + len / 2.0 } else { v.clamp(lo, hi) }
    };
    Point {
        x: inside(p.x, own.x, own.w, is_screen(own.x - 1.0, near.y), is_screen(own.max_x(), near.y)),
        y: inside(p.y, own.y, own.h, is_screen(near.x, own.y - 1.0), is_screen(near.x, own.max_y())),
    }
}

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

/// What is read from the seat: whether it has a keyboard and its current map.
#[derive(Default)]
struct SeatProbe {
    keyboard: bool,
    keymap: Option<String>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for SeatProbe {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_seat::WlSeat, ()> for SeatProbe {
    fn event(state: &mut Self, _: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event {
            state.keyboard = caps.contains(wl_seat::Capability::Keyboard);
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for SeatProbe {
    fn event(state: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } = event {
            let file = std::fs::File::from(fd);
            let mut bytes = vec![0u8; size as usize];
            // Without moving the file position, which the compositor can share with other clients.
            if std::os::unix::fs::FileExt::read_exact_at(&file, &mut bytes, 0).is_ok() {
                state.keymap = Some(String::from_utf8_lossy(&bytes).trim_end_matches('\0').to_string());
            }
        }
    }
}

/// The map for typing: characters outside the distribution, in codes without symbols in the compositor's map and in
/// the levels its shortcuts leave free.
pub fn typing_keymap() -> Keymap {
    keymap_in(&free_codes(), &Compositor::detect())
}

fn free_codes() -> Vec<u32> {
    // The seat provides the map of the last keyboard that typed. If that was one from the app (or fcitx5 with a copy
    // of its own), it is not the compositor's: its free codes say nothing about the shortcuts.
    let free = seat_keymap().filter(|text| !keymap::is_ours(text)).map(|text| keymap::free_codes(&text)).unwrap_or_default();
    if free.len() >= 4 { free } else { keymap::FALLBACK_FREE.to_vec() }
}

/// The map for typing in these codes, with the shortcuts that the compositor has now.
pub(super) fn keymap_in(free: &[u32], compositor: &Compositor) -> Keymap {
    let room = match compositor {
        // Without the list, only with capitals: shortcuts by code without modifiers are the most common.
        Compositor::Hyprland(_) => compositor
            .hypr_binds()
            .map(|binds| keymap::bind_room(&binds))
            .unwrap_or(keymap::BindRoom { levels: vec![true], codes: Vec::new() }),
        _ => keymap::BindRoom { levels: keymap::BOTH_LEVELS.to_vec(), codes: Vec::new() },
    };
    let free = free.iter().copied().filter(|code| !room.codes.contains(code)).collect();
    Keymap::new(free, &room.levels)
}

/// The compositor's current keyboard map, in XKB text. It goes over a separate connection: requesting the keyboard of
/// a seat that never had one is a protocol error and would close the virtual mouse and keyboard connection.
fn seat_keymap() -> Option<String> {
    let conn = super::connect().ok()?;
    let (globals, mut queue) = registry_queue_init::<SeatProbe>(&conn).ok()?;
    let qh = queue.handle();
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=5, ()).ok()?;
    let mut probe = SeatProbe::default();
    queue.roundtrip(&mut probe).ok()?;
    if !probe.keyboard {
        return None;
    }
    let keyboard = seat.get_keyboard(&qh, ());
    queue.roundtrip(&mut probe).ok()?;
    if keyboard.version() >= 3 {
        keyboard.release();
        let _ = conn.flush();
    }
    probe.keymap
}

delegate_noop!(State: ignore wl_seat::WlSeat);
delegate_noop!(State: zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1);
delegate_noop!(State: zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1);
delegate_noop!(State: zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1);

struct Devices {
    conn: Connection,
    queue: EventQueue<State>,
    seat: wl_seat::WlSeat,
    keyboards: zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    pointer: zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
    keyboard: zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
    keymap: Keymap,
    /// The codes without a symbol, read at the start: later on, the seat can give the map of the app itself.
    free: Vec<u32>,
    /// The shortcuts of the app with which the map was made (`UserWatch::shortcuts`).
    made_with: u64,
    /// The sent map lives until another is sent.
    _keymap_file: Option<Shm>,
}

fn time() -> u32 {
    (now_ms() as u64 & 0xFFFF_FFFF) as u32
}

impl Devices {
    fn open(shortcuts: u64) -> Result<Devices, String> {
        let conn = super::connect()?;
        let (globals, queue) = registry_queue_init::<State>(&conn).map_err(|e| format!("wayland: {e}"))?;
        let qh = queue.handle();
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).map_err(|_| "the compositor has no seat (wl_seat)".to_string())?;
        let pointers: zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1 = globals
            .bind(&qh, 1..=2, ())
            .map_err(|_| "the compositor does not allow a virtual mouse (no wlr-virtual-pointer)".to_string())?;
        let keyboards: zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| "the compositor does not allow a virtual keyboard (no virtual-keyboard)".to_string())?;
        let pointer = pointers.create_virtual_pointer(Some(&seat), &qh, ());
        let keyboard = keyboards.create_virtual_keyboard(&seat, &qh, ());
        let free = free_codes();
        let keymap = keymap_in(&free, &Compositor::detect());
        let mut devices = Devices { conn, queue, seat, keyboards, pointer, keyboard, keymap, free, made_with: shortcuts, _keymap_file: None };
        devices.send_keymap()?;
        devices.queue.roundtrip(&mut State).map_err(|e| format!("wayland: {e}"))?;
        Ok(devices)
    }

    /// A new keyboard with the current map. Hyprland only reads the map of a virtual keyboard when it becomes active,
    /// on its first key: a new map on the same keyboard does not reach the window if that keyboard already wrote
    /// something, and its characters are lost.
    fn renew_keyboard(&mut self) -> Result<(), String> {
        let qh = self.queue.handle();
        let keyboard = self.keyboards.create_virtual_keyboard(&self.seat, &qh, ());
        std::mem::replace(&mut self.keyboard, keyboard).destroy();
        self.send_keymap()?;
        self.queue.roundtrip(&mut State).map_err(|e| format!("wayland: {e}"))?;
        Ok(())
    }

    fn send_keymap(&mut self) -> Result<(), String> {
        let mut text = self.keymap.text().into_bytes();
        text.push(0);
        let mut file = Shm::new(text.len())?;
        file.bytes_mut().copy_from_slice(&text);
        self.keyboard.keymap(wl_keyboard::KeymapFormat::XkbV1 as u32, file.fd(), text.len() as u32);
        self._keymap_file = Some(file);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Rejection> {
        // Reads what arrived (nothing important) so it does not accumulate, and sends the pending data. With the
        // socket full, waits for the compositor to read, at most half a second.
        let deadline = now_ms() + 500.0;
        let mut wait = 0.0;
        loop {
            dispatch_for(&mut self.queue, &mut State, wait).map_err(|_| Rejection::InputFailed)?;
            if super::shm::flush(self.conn.flush()).map_err(|_| Rejection::InputFailed)? {
                return Ok(());
            }
            if now_ms() > deadline {
                return Err(Rejection::InputFailed);
            }
            wait = 10.0;
        }
    }

    fn move_to(&mut self, p: Point, layout: Rect) {
        let w = (layout.w * SUBPIXEL).max(1.0);
        let h = (layout.h * SUBPIXEL).max(1.0);
        let x = ((p.x - layout.x) * SUBPIXEL).clamp(0.0, w - 1.0);
        let y = ((p.y - layout.y) * SUBPIXEL).clamp(0.0, h - 1.0);
        self.pointer.motion_absolute(time(), x as u32, y as u32, w as u32, h as u32);
        self.pointer.frame();
    }

    fn button(&mut self, button: u32, down: bool) {
        let state = if down { wl_pointer::ButtonState::Pressed } else { wl_pointer::ButtonState::Released };
        self.pointer.button(time(), button, state);
        self.pointer.frame();
    }

    fn key(&mut self, code: u32, down: bool) {
        let state = if down { wl_keyboard::KeyState::Pressed } else { wl_keyboard::KeyState::Released };
        self.keyboard.key(time(), code, state as u32);
    }

    fn modifiers(&mut self, mask: u32) {
        self.keyboard.modifiers(mask, 0, 0, 0);
    }
}

pub struct LinInput {
    devices: Mutex<Devices>,
    frames: Arc<LinFrames>,
    watch: Arc<UserWatch>,
    log: Log,
}

impl LinInput {
    pub fn start(frames: Arc<LinFrames>, watch: Arc<UserWatch>, log: Log) -> Result<Arc<LinInput>, String> {
        let devices = Devices::open(watch.shortcuts())?;
        log.write("keyboard_map", serde_json::json!({"spare_codes": devices.keymap.slots(), "shift_levels": devices.keymap.levels()}));
        Ok(Arc::new(LinInput { devices: Mutex::new(devices), frames, watch, log }))
    }

    /// Makes the map again if the talk key is another one since it was made: a character on the key of a shortcut would be heard
    /// as the talk key. True if it did.
    fn follow_shortcuts(&self, d: &mut Devices) -> bool {
        let shortcuts = self.watch.shortcuts();
        if d.made_with == shortcuts {
            return false;
        }
        d.made_with = shortcuts;
        d.keymap = keymap_in(&d.free, &Compositor::detect());
        true
    }

    fn devices(&self) -> std::sync::MutexGuard<'_, Devices> {
        self.devices.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The user does not have the talk key held down like Ctrl: with it, a click would be a Ctrl+click. If the
    /// focused app does not see it, there is no need to wait.
    fn modifiers_up(&self) -> Result<(), Rejection> {
        let start = now_ms();
        while self.watch.talk_seen() {
            if now_ms() - start > MODIFIER_WAIT_MS {
                return Err(Rejection::InputFailed);
            }
            sleep_ms(10.0);
        }
        Ok(())
    }

    fn pointer_to(&self, d: &mut Devices, p: Point) {
        let monitors = self.frames.places();
        let p = off_the_edge(p, &monitors);
        self.watch.own_pointer(p);
        d.move_to(p, outline(&monitors));
    }

    fn press(&self, p: Point, button: u32, count: u32) -> Result<(), Rejection> {
        self.modifiers_up()?;
        {
            let mut d = self.devices();
            self.pointer_to(&mut d, p);
            d.flush()?;
        }
        sleep_ms(HOVER_MS);
        let mut d = self.devices();
        for _ in 0..count.clamp(1, 3) {
            self.watch.own_button();
            d.button(button, true);
            d.button(button, false);
        }
        d.flush()
    }

    /// The talk key (right Ctrl) down or up, as the user would press it: without the mark of the app and the modifier
    /// set after the key, as xkb does. Only for the test gestures (`touch`).
    pub fn talk_key(&self, down: bool) -> Result<(), Rejection> {
        let mut d = self.devices();
        d.key(keymap::KEY_RIGHTCTRL, down);
        d.modifiers(if down { keymap::CTRL } else { 0 });
        d.flush()
    }

    /// A shortcut: modifiers down, the key, and everything up in reverse order.
    fn chord(&self, chord: &KeyChord) -> Result<(), Rejection> {
        let code = keymap::named(&chord.key).ok_or(Rejection::InputFailed)?;
        let (mods, mask) = keymap::modifiers(chord);
        let mut d = self.devices();
        for m in &mods {
            d.key(*m, true);
        }
        d.modifiers(mask);
        self.watch.own_key(code);
        d.key(code, true);
        d.key(code, false);
        for m in mods.iter().rev() {
            d.key(*m, false);
        }
        d.modifiers(0);
        d.flush()
    }

    /// One character at a time, with its pause. If the user takes over halfway, it stops there.
    fn text(&self, text: &str) -> Result<(), Rejection> {
        self.modifiers_up()?;
        let seen = self.watch.takeovers();
        let gap = type_gap_ms();
        let chars: Vec<char> = text.chars().filter(|c| *c != '\r').collect();
        for (i, &c) in chars.iter().enumerate() {
            if i > 0 {
                sleep_ms(gap);
                if self.watch.takeovers() != seen {
                    return Err(Rejection::PartialInput);
                }
            }
            let mut d = self.devices();
            let is_new = self.follow_shortcuts(&mut d);
            if d.keymap.make_room_for(&chars[i..]) || is_new {
                d.renew_keyboard().map_err(|_| Rejection::InputFailed)?;
            }
            // A newline is Enter and a tab is Tab (they are in the distribution).
            let Some(stroke) = d.keymap.stroke(c) else { continue };
            let code = stroke.code;
            if stroke.shift {
                d.key(KEY_LEFTSHIFT, true);
                d.modifiers(SHIFT);
            }
            self.watch.own_key(code);
            d.key(code, true);
            d.key(code, false);
            if stroke.shift {
                d.key(KEY_LEFTSHIFT, false);
                d.modifiers(0);
            }
            d.flush()?;
        }
        Ok(())
    }

    fn scroll(&self, p: Point, lines: i32) -> Result<(), Rejection> {
        {
            let mut d = self.devices();
            self.pointer_to(&mut d, p);
            d.flush()?;
        }
        sleep_ms(HOVER_MS);
        // A wheel notch is three lines; at least one notch.
        let notches = ((lines.abs() as f64 / 3.0).round().max(1.0) as i32) * lines.signum();
        let mut d = self.devices();
        d.pointer.axis_source(wl_pointer::AxisSource::Wheel);
        d.pointer.axis_discrete(time(), wl_pointer::Axis::VerticalScroll, 15.0 * notches as f64, notches);
        d.pointer.frame();
        d.flush()
    }
}

impl InputSink for LinInput {
    fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
        // With the session locked, nothing: what is written would go to the password field of the lock screen.
        // Releasing the button of a started drag, yes.
        if !matches!(action, InputAction::DragUp(_)) && self.watch.session_locked() {
            return Err(Rejection::SessionLocked);
        }
        self.watch.acting();
        let result = match action {
            InputAction::Click(p, count) => self.press(*p, BTN_LEFT, *count),
            InputAction::RightClick(p) => self.press(*p, BTN_RIGHT, 1),
            InputAction::Move(p) | InputAction::DragMove(p) => {
                let mut d = self.devices();
                self.pointer_to(&mut d, *p);
                d.flush()
            }
            InputAction::DragDown(p) => {
                self.modifiers_up()?;
                {
                    let mut d = self.devices();
                    self.pointer_to(&mut d, *p);
                    d.flush()?;
                }
                sleep_ms(HOVER_MS);
                let mut d = self.devices();
                self.watch.own_button();
                d.button(BTN_LEFT, true);
                d.flush()
            }
            InputAction::DragUp(p) => {
                let mut d = self.devices();
                self.pointer_to(&mut d, *p);
                self.watch.own_button();
                d.button(BTN_LEFT, false);
                d.flush()
            }
            InputAction::Scroll(p, lines) => self.scroll(*p, *lines),
            InputAction::Key(c) => {
                self.modifiers_up()?;
                self.chord(c)
            }
            InputAction::Text(t) => self.text(t),
        };
        if let Err(e) = &result {
            // Only the action type: the written text does not go to the log.
            let kind = match action {
                InputAction::Click(..) => "click",
                InputAction::RightClick(_) => "right_click",
                InputAction::Move(_) => "move",
                InputAction::DragDown(_) | InputAction::DragMove(_) | InputAction::DragUp(_) => "drag",
                InputAction::Scroll(..) => "scroll",
                InputAction::Key(_) => "key",
                InputAction::Text(_) => "text",
            };
            self.log.write("input_failed", serde_json::json!({"action": kind, "reason": e.code()}));
        }
        result
    }

    fn check_listening(&self) -> Result<(), Rejection> {
        self.watch.check_alive()
    }

    fn keys_held(&self) -> bool {
        self.watch.talk_seen()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_never_touches_the_outer_edge() {
        // Omarchy: 1600x900 logical, with the LAN Mouse strip at x = 0.
        let screen = [Rect { x: 0.0, y: 0.0, w: 1600.0, h: 900.0 }];
        assert_eq!(off_the_edge(Point { x: 0.0, y: 450.0 }, &screen), Point { x: 2.0, y: 450.0 });
        assert_eq!(off_the_edge(Point { x: 1599.0, y: 0.0 }, &screen), Point { x: 1597.0, y: 2.0 });
        assert_eq!(off_the_edge(Point { x: 800.0, y: 899.5 }, &screen), Point { x: 800.0, y: 897.0 });
        // The inside does not move.
        assert_eq!(off_the_edge(Point { x: 3.0, y: 4.0 }, &screen), Point { x: 3.0, y: 4.0 });
        // Two screens, one to the left of the other: only the outer edge counts. Between them each point stays on its own.
        let two = [Rect { x: -1920.0, y: 0.0, w: 1920.0, h: 1080.0 }, screen[0]];
        assert_eq!(off_the_edge(Point { x: 0.0, y: 500.0 }, &two), Point { x: 0.5, y: 500.0 });
        assert_eq!(off_the_edge(Point { x: 1.0, y: 500.0 }, &two), Point { x: 1.0, y: 500.0 });
        assert_eq!(off_the_edge(Point { x: -1.0, y: 500.0 }, &two), Point { x: -1.0, y: 500.0 });
        assert_eq!(off_the_edge(Point { x: -0.4, y: 500.0 }, &two), Point { x: -1.0, y: 500.0 });
        assert_eq!(off_the_edge(Point { x: -1920.0, y: 500.0 }, &two), Point { x: -1918.0, y: 500.0 });
        // The one on the left goes further down: there, its right edge is an outer one. And the other one ends before.
        assert_eq!(off_the_edge(Point { x: -1.0, y: 1000.0 }, &two), Point { x: -3.0, y: 1000.0 });
        assert_eq!(off_the_edge(Point { x: 800.0, y: 899.5 }, &two), Point { x: 800.0, y: 897.0 });
        // Out of all of them, it goes to the nearest.
        assert_eq!(off_the_edge(Point { x: 1600.0, y: 500.0 }, &two), Point { x: 1597.0, y: 500.0 });
        assert_eq!(off_the_edge(Point { x: 5.0, y: 5.0 }, &[]), Point { x: 5.0, y: 5.0 });
    }
}
