//! Wayland virtual mouse and keyboard (wlr-virtual-pointer and virtual-keyboard), on a single connection so the
//! compositor receives clicks and keys in the order they are sent. The pointer is moved to logical coordinates of the
//! bounding box of all monitors; the keyboard carries its own `keymap`, so it types the same regardless of the user's
//! distribution.

use std::path::Path;
use std::sync::{Arc, Mutex};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_keyboard, wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1};
use wayland_protocols_wlr::virtual_pointer::v1::client::{zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1};

use super::capture::LinFrames;
use super::compositor::Compositor;
use super::keymap::{self, Keymap, Stroke};
use super::shm::{Shm, dispatch_for};
use super::watch::UserWatch;
use crate::core::clock::{now_ms, sleep_ms};
use crate::core::commands::KeyChord;
use crate::core::gate::{InputAction, InputSink};
use crate::core::geometry::{Point, Rect};
use crate::core::log::Log;
use crate::core::rejection::Rejection;
use crate::core::safety::Pid;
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

/// If a program is made with Chromium: a browser, or an app that is a page inside. All of them have beside them what their pages start
/// from. `proc` is where the system shows the programs that are running, each with the disk that it sees.
fn is_chromium(proc: &Path, pid: Pid) -> bool {
    let program = proc.join(pid.to_string());
    let Ok(exe) = std::fs::read_link(program.join("exe")) else { return false };
    let Some(folder) = exe.parent().and_then(|folder| folder.strip_prefix("/").ok()) else { return false };
    let beside = program.join("root").join(folder);
    ["v8_context_snapshot.bin", "snapshot_blob.bin"].iter().any(|file| beside.join(file).exists())
}

/// If emojis have to go by their number to the window that has the focus, and nothing takes the keys for it.
fn takes_numbers(compositor: &Compositor, keymap: &Keymap) -> bool {
    compositor.focused_on_wayland().is_some_and(|pid| is_chromium(Path::new("/proc"), pid))
        && compositor.hypr_binds().is_none_or(|binds| keymap.numbers_are_free(&binds))
}

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

/// The map for typing.
pub fn typing_keymap() -> Keymap {
    keymap_on(&Compositor::detect())
}

/// The map for typing on this compositor, with the shortcuts that it has now. Without their list, as if none had AltGr: few do.
pub(super) fn keymap_on(compositor: &Compositor) -> Keymap {
    compositor.hypr_binds().map_or_else(Keymap::default, |binds| Keymap::new(keymap::free_altgr(&binds)))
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
    /// The sent map lives until another is sent.
    _keymap_file: Option<Shm>,
}

fn time() -> u32 {
    (now_ms() as u64 & 0xFFFF_FFFF) as u32
}

impl Devices {
    fn open() -> Result<Devices, String> {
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
        let mut devices = Devices { conn, queue, seat, keyboards, pointer, keyboard, keymap: typing_keymap(), _keymap_file: None };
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
        let devices = Devices::open()?;
        log.write("keyboard_map", serde_json::json!({"altgr": devices.keymap.altgr(), "room": devices.keymap.capacity()}));
        Ok(Arc::new(LinInput { devices: Mutex::new(devices), frames, watch, log }))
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

    /// A key down and up, with its modifiers: `held` are the keys of those that are pressed too, and not only said.
    fn strike(&self, d: &mut Devices, held: &[u32], stroke: Stroke) {
        held.iter().for_each(|key| d.key(*key, true));
        if stroke.mods != 0 {
            d.modifiers(stroke.mods);
        }
        self.watch.own_key(stroke.code);
        d.key(stroke.code, true);
        d.key(stroke.code, false);
        held.iter().rev().for_each(|key| d.key(*key, false));
        if stroke.mods != 0 {
            d.modifiers(0);
        }
    }

    /// One character at a time, with its pause. If the user takes over halfway, it stops there.
    fn text(&self, text: &str) -> Result<(), Rejection> {
        self.modifiers_up()?;
        let seen = self.watch.takeovers();
        let gap = type_gap_ms();
        let chars: Vec<char> = text.chars().filter(|c| *c != '\r').collect();
        let has_wide = chars.iter().any(|c| keymap::is_wide(*c));
        let takes_numbers = has_wide && takes_numbers(&Compositor::detect(), &self.devices().keymap);
        if has_wide {
            self.log.write("emojis", serde_json::json!({"by_number": takes_numbers}));
        }
        let is_by_number = |c: char| takes_numbers && keymap::is_wide(c);
        for (i, &c) in chars.iter().enumerate() {
            if i > 0 {
                sleep_ms(gap);
                if self.watch.takeovers() != seen {
                    return Err(Rejection::PartialInput);
                }
            }
            let mut d = self.devices();
            if is_by_number(c) {
                // Only said, and not pressed: a shortcut could be on Ctrl and Shift themselves.
                d.keymap.by_number(c).into_iter().for_each(|stroke| self.strike(&mut d, &[], stroke));
                d.flush()?;
                continue;
            }
            let by_key: Vec<char> = chars[i..].iter().copied().filter(|c| !is_by_number(*c)).collect();
            if d.keymap.make_room_for(&by_key) {
                d.renew_keyboard().map_err(|_| Rejection::InputFailed)?;
            }
            // A newline is Enter and a tab is Tab (they are in the distribution).
            let Some(stroke) = d.keymap.stroke(c) else { continue };
            self.strike(&mut d, &stroke.held(), stroke);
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
    fn what_is_made_with_chromium_is_known_by_what_is_beside_it() {
        let proc = std::env::temp_dir().join(format!("skydive-proc-{}", std::process::id()));
        // As the system shows a program: where it is, and the disk that it sees, which in a sandbox is not the one of everybody.
        let program = |pid: Pid, exe: &str, beside: &[&str]| {
            let shown = proc.join(pid.to_string());
            let folder = shown.join("root").join(Path::new(exe).parent().unwrap().strip_prefix("/").unwrap());
            std::fs::create_dir_all(&folder).unwrap();
            std::os::unix::fs::symlink(exe, shown.join("exe")).unwrap();
            beside.iter().for_each(|file| std::fs::write(folder.join(file), "").unwrap());
        };
        program(1, "/opt/google/chrome/chrome", &["icudtl.dat", "v8_context_snapshot.bin"]);
        program(2, "/app/some-chat/some-chat", &["snapshot_blob.bin"]);
        program(3, "/usr/bin/foot", &["bash"]);
        let found = [1, 2, 3, 4].map(|pid| is_chromium(&proc, pid));
        std::fs::remove_dir_all(&proc).unwrap();
        assert_eq!(found, [true, true, false, false]);
    }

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
