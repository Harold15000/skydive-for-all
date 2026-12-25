//! The compositor via its command socket: Hyprland (`.socket.sock`, JSON) or sway (i3-ipc, for tests and sway users).
//! Provides windows, focused monitor, pointer, opens apps, and sets shortcuts.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;

use crate::core::geometry::{Point, Rect};
use crate::core::safety::Pid;

/// A window or layer (bar, notifications, launcher) on screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: u64,
    pub pid: Pid,
    /// The window class (app_id in Wayland) or the layer namespace, in lowercase.
    pub class: String,
    pub title: String,
    pub rect: Rect,
    pub focused: bool,
    /// 0 for normal windows; 1 for overlay layers (bars, launchers, notifications); -1 for underlay layers
    /// (background).
    pub layer: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Compositor {
    Hyprland(PathBuf),
    Sway(PathBuf),
    /// Another Wayland compositor: no window list.
    Other,
}

const IPC_TIMEOUT: Duration = Duration::from_millis(1500);

impl Compositor {
    pub fn detect() -> Compositor {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        if let (Some(sig), Some(runtime)) = (std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE"), runtime.as_ref()) {
            let socket = runtime.join("hypr").join(sig).join(".socket.sock");
            if socket.exists() {
                return Compositor::Hyprland(socket);
            }
        }
        if let Some(sock) = std::env::var_os("SWAYSOCK").map(PathBuf::from) {
            if sock.exists() {
                return Compositor::Sway(sock);
            }
        }
        Compositor::Other
    }

    pub fn name(&self) -> &'static str {
        match self {
            Compositor::Hyprland(_) => "hyprland",
            Compositor::Sway(_) => "sway",
            Compositor::Other => "other",
        }
    }

    /// A Hyprland command («j/clients», «dispatch exec …»). The response text.
    pub fn hypr(&self, command: &str) -> Result<String, String> {
        let Compositor::Hyprland(socket) = self else { return Err("not Hyprland".into()) };
        let mut stream = UnixStream::connect(socket).map_err(|e| format!("hyprland: {e}"))?;
        stream.set_read_timeout(Some(IPC_TIMEOUT)).ok();
        stream.set_write_timeout(Some(IPC_TIMEOUT)).ok();
        stream.write_all(command.as_bytes()).map_err(|e| format!("hyprland: {e}"))?;
        let mut out = String::new();
        stream.read_to_string(&mut out).map_err(|e| format!("hyprland: {e}"))?;
        Ok(out)
    }

    fn hypr_json(&self, what: &str) -> Option<Value> {
        serde_json::from_str(&self.hypr(&format!("j/{what}")).ok()?).ok()
    }

    /// Hyprland shortcuts (`j/binds`). None on another compositor or if it does not respond.
    pub fn hypr_binds(&self) -> Option<Value> {
        self.hypr_json("binds")
    }

    /// An i3-ipc message to sway: type and content. The response content, already read as JSON.
    fn sway(&self, kind: u32, payload: &str) -> Option<Value> {
        let Compositor::Sway(socket) = self else { return None };
        let mut stream = UnixStream::connect(socket).ok()?;
        stream.set_read_timeout(Some(IPC_TIMEOUT)).ok();
        let mut message = b"i3-ipc".to_vec();
        message.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
        message.extend_from_slice(&kind.to_ne_bytes());
        message.extend_from_slice(payload.as_bytes());
        stream.write_all(&message).ok()?;
        let mut header = [0u8; 14];
        stream.read_exact(&mut header).ok()?;
        let len = u32::from_ne_bytes(header[6..10].try_into().ok()?) as usize;
        let mut body = vec![0u8; len];
        stream.read_exact(&mut body).ok()?;
        serde_json::from_slice(&body).ok()
    }

    /// The session is locked. While locked, what the app writes goes to the lock screen: its password field, and with
    /// several failed attempts PAM blocks the account. Hyprland reports this per monitor: it cannot be «solitary» via
    /// `LOCK`. No need to know what locks it: in Omarchy it is its shell (quickshell), not hyprlock. In sway it is
    /// unknown: false.
    pub fn session_locked(&self) -> bool {
        match self {
            Compositor::Hyprland(_) => self.hypr_json("monitors").is_some_and(|m| monitors_locked(&m)),
            _ => false,
        }
    }

    /// Visible windows and layers, front to back (approximate: Wayland does not provide the real order).
    pub fn windows(&self) -> Vec<Window> {
        match self {
            Compositor::Hyprland(_) => self.hypr_windows(),
            Compositor::Sway(_) => self.sway(4, "").map(|tree| sway_windows(&tree)).unwrap_or_default(),
            Compositor::Other => Vec::new(),
        }
    }

    /// The windows of every workspace, also of the ones that are not showing.
    pub fn every_window(&self) -> Vec<Window> {
        match self {
            Compositor::Hyprland(_) => self.hypr_json("clients").map(|c| hypr_every_client(&c)).unwrap_or_default(),
            Compositor::Sway(_) => self.sway(4, "").map(|tree| sway_every_window(&tree)).unwrap_or_default(),
            Compositor::Other => Vec::new(),
        }
    }

    fn hypr_windows(&self) -> Vec<Window> {
        let (Some(clients), Some(monitors)) = (self.hypr_json("clients"), self.hypr_json("monitors")) else { return Vec::new() };
        let mut out = hypr_clients(&clients, &monitors);
        if let Some(layers) = self.hypr_json("layers") {
            let (front, back) = hypr_layers(&layers);
            out.splice(0..0, front);
            out.extend(back);
        }
        out
    }

    /// The window with keyboard focus.
    pub fn focused(&self) -> Option<Window> {
        match self {
            Compositor::Hyprland(_) => {
                let active = self.hypr_json("activewindow")?;
                let w = hypr_client(&active, 0)?;
                Some(Window { focused: true, ..w })
            }
            Compositor::Sway(_) => self.sway(4, "").and_then(|tree| sway_windows(&tree).into_iter().find(|w| w.focused)),
            Compositor::Other => None,
        }
    }

    /// The program of the window with keyboard focus, if it is a window of Wayland. None for one of X11, and if it is not known.
    pub fn focused_on_wayland(&self) -> Option<Pid> {
        match self {
            Compositor::Hyprland(_) => hypr_on_wayland(&self.hypr_json("activewindow")?),
            Compositor::Sway(_) => sway_on_wayland(&self.sway(4, "")?),
            Compositor::Other => None,
        }
    }

    /// The name of the focused monitor.
    pub fn focused_output(&self) -> Option<String> {
        let list = match self {
            Compositor::Hyprland(_) => self.hypr_json("monitors")?,
            Compositor::Sway(_) => self.sway(3, "")?,
            Compositor::Other => return None,
        };
        list.as_array()?.iter().find(|m| m["focused"].as_bool() == Some(true)).and_then(|m| m["name"].as_str()).map(str::to_string)
    }

    /// Where each monitor is, in logical coordinates (Hyprland only).
    pub fn places(&self) -> Vec<Rect> {
        self.hypr_json("monitors").map(|monitors| hypr_places(&monitors)).unwrap_or_default()
    }

    /// Pointer position, in logical coordinates (Hyprland only).
    pub fn cursor(&self) -> Option<Point> {
        let pos = self.hypr_json("cursorpos")?;
        Some(Point::new(pos["x"].as_f64()?, pos["y"].as_f64()?))
    }

    /// Whether this Hyprland reads its configuration in Lua (0.56 with `hyprland.lua`, like Omarchy). Then `dispatch`
    /// is Lua code (`hl.dispatch(…)`) and `keyword` does not apply. Asked once; if the socket fails it is not
    /// recorded.
    pub fn hypr_lua(&self) -> bool {
        static LUA: Mutex<Option<bool>> = Mutex::new(None);
        let mut known = LUA.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(lua) = *known {
            return lua;
        }
        // With the classic config, it replies «eval is only supported with the lua config manager»; an old Hyprland,
        // «unknown request».
        let Ok(reply) = self.hypr("eval local _ = 1") else { return false };
        let lua = reply.trim() == "ok";
        *known = Some(lua);
        lua
    }

    /// What changes on a monitor while nobody waits for a copy of it is never told to who asks for the next change: Hyprland, up to
    /// 0.55. Also one that does not say its number.
    pub fn misses_changes(&self) -> bool {
        matches!(self, Compositor::Hyprland(_)) && self.hypr_json("version").is_none_or(|version| hypr_misses_changes(&version))
    }

    /// Runs a shell command from the compositor (so that what it opens stays out of the process tree of this app).
    pub fn exec(&self, command: &str) -> Result<(), String> {
        self.launch(command, None)
    }

    /// Same, in a floating, centered window of that logical size where possible (in Hyprland, with rules that apply
    /// only to that window).
    pub fn exec_floating(&self, command: &str, size: (u32, u32)) -> Result<(), String> {
        self.launch(command, Some(size))
    }

    fn launch(&self, command: &str, floating: Option<(u32, u32)>) -> Result<(), String> {
        match self {
            Compositor::Hyprland(_) => {
                let request = match (self.hypr_lua(), floating) {
                    (true, None) => format!("dispatch hl.dsp.exec_cmd({})", lua_string(command)),
                    (true, Some((w, h))) => format!(
                        "dispatch hl.dsp.exec_cmd({}, {{ float = true, center = true, size = {{ {w}, {h} }} }})",
                        lua_string(command)
                    ),
                    (false, None) => format!("dispatch exec {command}"),
                    (false, Some((w, h))) => format!("dispatch exec [float; size {w} {h}; center] {command}"),
                };
                expect_ok(self.hypr(&request)?)
            }
            Compositor::Sway(_) => sway_ok(self.sway(0, &format!("exec {command}"))),
            Compositor::Other => {
                std::process::Command::new("sh")
                    .args(["-c", &format!("setsid -f {command} >/dev/null 2>&1")])
                    .spawn()
                    .and_then(|mut c| c.wait())
                    .map_err(|e| format!("could not launch it: {e}"))?;
                Ok(())
            }
        }
    }

    /// Brings an already open window to the front.
    pub fn focus_window(&self, id: u64) -> Result<(), String> {
        match self {
            Compositor::Hyprland(_) => {
                let request = if self.hypr_lua() {
                    format!("dispatch hl.dsp.focus({{ window = \"address:0x{id:x}\" }})")
                } else {
                    format!("dispatch focuswindow address:0x{id:x}")
                };
                expect_ok(self.hypr(&request)?)
            }
            Compositor::Sway(_) => sway_ok(self.sway(0, &format!("[con_id={id}] focus"))),
            Compositor::Other => Err("this compositor does not let windows be brought to the front".into()),
        }
    }

    /// The keyboard, to the monitor with this name: the next window opens there.
    pub fn focus_output(&self, name: &str) -> Result<(), String> {
        match self {
            Compositor::Hyprland(_) => {
                let request = if self.hypr_lua() {
                    format!("dispatch hl.dsp.focus({{ monitor = {} }})", lua_string(name))
                } else {
                    format!("dispatch focusmonitor {name}")
                };
                expect_ok(self.hypr(&request)?)
            }
            Compositor::Sway(_) => sway_ok(self.sway(0, &format!("focus output \"{name}\""))),
            Compositor::Other => Err("this compositor does not let a monitor be chosen".into()),
        }
    }

    /// Takes a window to the monitor with this name, and leaves it in front.
    pub fn move_to_output(&self, id: u64, name: &str) -> Result<(), String> {
        match self {
            Compositor::Hyprland(_) => {
                hypr_move(&|request| self.hypr(request), self.hypr_lua(), id, name)?;
                self.focus_window(id)
            }
            Compositor::Sway(_) => sway_ok(self.sway(0, &format!("[con_id={id}] move container to output \"{name}\"; [con_id={id}] focus"))),
            Compositor::Other => Err("this compositor does not let windows be moved".into()),
        }
    }

    /// Several Hyprland commands at once («keyword bindn …»). Errors if any did not return «ok».
    pub fn hypr_batch(&self, commands: &[String]) -> Result<(), String> {
        let reply = self.hypr(&format!("[[BATCH]]{}", commands.join(";")))?;
        if reply.split("\n\n").all(|part| part.trim().is_empty() || part.trim() == "ok") {
            Ok(())
        } else {
            Err(format!("hyprland: {}", reply.trim()))
        }
    }
}

fn hypr_misses_changes(version: &Value) -> bool {
    // The old ones only have the tag of their code: «v0.41.2».
    let text = version["version"].as_str().or(version["tag"].as_str()).unwrap_or_default();
    let mut parts = text.trim_start_matches('v').split(['.', '-']).map(|part| part.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) < (0, 56)
}

/// Takes a window to the monitor with this name, to where it can be seen.
fn hypr_move(ask: &dyn Fn(&str) -> Result<String, String>, lua: bool, id: u64, name: &str) -> Result<(), String> {
    let read = |what: &str| ask(what).ok().and_then(|reply| serde_json::from_str::<Value>(&reply).ok());
    let monitors = read("j/monitors").ok_or("hyprland did not answer")?;
    let monitor = monitors.as_array().into_iter().flatten().find(|m| m["name"] == name).ok_or("that monitor is gone")?;
    let answer = ask(&hypr_to_output(lua, id, monitor))?;
    let clients = read("j/clients").unwrap_or_default();
    let is_it = |c: &&Value| hypr_client(c, 0).is_some_and(|w| w.id == id);
    let window = clients.as_array().into_iter().flatten().find(is_it);
    // Of the workspace that shows there: it has gone, or it was already, which some versions answer as an error.
    let showing = hypr_workspace(&monitor["activeWorkspace"]);
    let Some(window) = window.filter(|w| showing.is_some() && hypr_workspace(&w["workspace"]) == showing) else {
        return expect_ok(answer);
    };
    for request in hypr_back_in_sight(lua, window, monitor) {
        expect_ok(ask(&request)?)?;
    }
    Ok(())
}

/// What takes a window to this monitor (of `j/monitors`), with the configuration of Hyprland in Lua or the classic one.
fn hypr_to_output(lua: bool, id: u64, monitor: &Value) -> String {
    if lua {
        let name = lua_string(monitor["name"].as_str().unwrap_or_default());
        return format!("dispatch hl.dsp.window.move({{ window = \"address:0x{id:x}\", monitor = {name}, follow = true }})");
    }
    // `movewindow mon:` moves the active window, and this one is not if a launcher keeps the keyboard.
    let showing = &monitor["activeWorkspace"];
    let workspace = match showing["id"].as_i64() {
        Some(number) if number > 0 => number.to_string(),
        _ => format!("name:{}", showing["name"].as_str().unwrap_or_default()),
    };
    format!("dispatch movetoworkspace {workspace},address:0x{id:x}")
}

/// What takes a floating window to the middle of its monitor, if any of it is out: some versions of Hyprland leave it as far from the
/// corner as it was, also if the monitor is smaller, and others only bring it back if its middle is out. One that does not fit is
/// made as big as the monitor.
fn hypr_back_in_sight(lua: bool, window: &Value, monitor: &Value) -> Vec<String> {
    let place = hypr_place(monitor);
    let floating = hypr_client(window, 0).filter(|_| window["floating"].as_bool() == Some(true));
    let is_there = |rect: &Rect| rect.intersection(&place) == Some(*rect);
    let Some(Window { id, rect, .. }) = floating.filter(|w| !is_there(&w.rect)) else { return Vec::new() };
    let request = |what: &str, x: f64, y: f64| {
        if lua {
            format!("dispatch hl.dsp.window.{what}({{ window = \"address:0x{id:x}\", x = {x:.0}, y = {y:.0} }})")
        } else {
            format!("dispatch {what}windowpixel exact {x:.0} {y:.0},address:0x{id:x}")
        }
    };
    let (w, h) = (rect.w.min(place.w), rect.h.min(place.h));
    let resize = ((w, h) != (rect.w, rect.h)).then(|| request("resize", w, h));
    let to_the_middle = request("move", place.x + (place.w - w) / 2.0, place.y + (place.h - h) / 2.0);
    resize.into_iter().chain([to_the_middle]).collect()
}

/// Any text as a quoted Lua string: backslashes, quotes and control characters, escaped.
pub(super) fn lua_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\{:03}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn expect_ok(reply: String) -> Result<(), String> {
    if reply.trim() == "ok" { Ok(()) } else { Err(format!("hyprland: {}", reply.trim())) }
}

fn sway_ok(reply: Option<Value>) -> Result<(), String> {
    let reply = reply.ok_or("sway did not answer")?;
    let all = reply.as_array().is_some_and(|a| a.iter().all(|r| r["success"].as_bool() == Some(true)));
    if all { Ok(()) } else { Err(format!("sway: {reply}")) }
}

fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

fn hypr_client(c: &Value, layer: i32) -> Option<Window> {
    let address = c["address"].as_str()?;
    let id = u64::from_str_radix(address.trim_start_matches("0x"), 16).ok()?;
    Some(Window {
        id,
        pid: c["pid"].as_i64().filter(|p| *p > 0).unwrap_or(0) as Pid,
        class: c["class"].as_str().unwrap_or_default().to_lowercase(),
        title: c["title"].as_str().unwrap_or_default().to_string(),
        rect: Rect::new(number(&c["at"][0]), number(&c["at"][1]), number(&c["size"][0]), number(&c["size"][1])),
        focused: false,
        layer,
    })
}

/// What tells a workspace from the others: its number or, from Hyprland 0.57 on, the address of one that only has a name or is
/// special. None: there is no workspace.
fn hypr_workspace(workspace: &Value) -> Option<&Value> {
    let number = Some(&workspace["id"]).filter(|id| id.as_i64().is_some_and(|id| id != 0));
    number.or_else(|| Some(&workspace["address"]).filter(|address| address.as_str().is_some_and(|a| !a.is_empty())))
}

/// The program of this window of Hyprland (`j/activewindow`), if it is of Wayland.
fn hypr_on_wayland(active: &Value) -> Option<Pid> {
    let is_of_wayland = active["xwayland"].as_bool() == Some(false);
    hypr_client(active, 0).filter(|w| is_of_wayland && w.pid > 0).map(|w| w.pid)
}

/// The program of the focused window in this part of the tree of sway, if it is of Wayland.
fn sway_on_wayland(node: &Value) -> Option<Pid> {
    if node["focused"].as_bool() == Some(true) {
        return node["pid"].as_u64().filter(|pid| *pid > 0 && node["shell"] == "xdg_shell").map(|pid| pid as Pid);
    }
    let inside = [&node["nodes"], &node["floating_nodes"]].into_iter().filter_map(Value::as_array).flatten();
    inside.into_iter().find_map(sway_on_wayland)
}

/// Hyprland windows in the visible workspaces: full-screen, pinned and floating in front; among them, the most
/// recently used first.
fn hypr_clients(clients: &Value, monitors: &Value) -> Vec<Window> {
    let monitors: Vec<&Value> = monitors.as_array().into_iter().flatten().collect();
    let showing = monitors.iter().flat_map(|m| [&m["activeWorkspace"], &m["specialWorkspace"]].map(|w| (w, hypr_place(m))));
    let visible: Vec<(&Value, Rect)> = showing.filter_map(|(w, place)| Some((hypr_workspace(w)?, place))).collect();
    let place_of = |c: &Value| hypr_workspace(&c["workspace"]).and_then(|w| visible.iter().find(|v| v.0 == w)).map(|v| v.1);
    let mut list: Vec<(i64, i64, i64, i64, Window)> = clients
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["mapped"].as_bool() != Some(false) && c["hidden"].as_bool() != Some(true))
        .filter(|c| place_of(c).is_some() || c["pinned"].as_bool() == Some(true))
        .filter_map(|c| {
            let mut w = hypr_client(c, 0)?;
            let fullscreen = c["fullscreen"].as_i64().unwrap_or(0).min(1);
            let pinned = i64::from(c["pinned"].as_bool() == Some(true));
            let floating = i64::from(c["floating"].as_bool() == Some(true));
            // A tiled one is only seen on its monitor. The scrolling layout leaves columns out, where the monitor beside is.
            if let Some(place) = place_of(c).filter(|_| monitors.len() > 1 && pinned + floating == 0) {
                w.rect = w.rect.intersection(&place).unwrap_or(Rect::new(place.x, place.y, 0.0, 0.0));
            }
            let history = c["focusHistoryID"].as_i64().unwrap_or(i64::MAX);
            Some((-fullscreen, -pinned, -floating, history, Window { focused: history == 0, ..w }))
        })
        .collect();
    list.sort_by_key(|t| (t.0, t.1, t.2, t.3));
    list.into_iter().map(|t| t.4).collect()
}

fn hypr_every_client(clients: &Value) -> Vec<Window> {
    clients.as_array().into_iter().flatten().filter_map(|c| hypr_client(c, 0)).collect()
}

/// Some Hyprland monitor (`j/monitors`) says the session is locked: `LOCK` in `solitaryBlockedBy`.
fn monitors_locked(monitors: &Value) -> bool {
    monitors.as_array().is_some_and(|all| {
        all.iter().any(|m| m["solitaryBlockedBy"].as_array().is_some_and(|why| why.iter().any(|w| w == "LOCK")))
    })
}

fn hypr_places(monitors: &Value) -> Vec<Rect> {
    monitors.as_array().into_iter().flatten().map(hypr_place).collect()
}

fn hypr_place(monitor: &Value) -> Rect {
    let (w, h) = (number(&monitor["width"]), number(&monitor["height"]));
    let (w, h) = if monitor["transform"].as_i64().unwrap_or(0) % 2 == 0 { (w, h) } else { (h, w) };
    let scale = monitor["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
    Rect::new(number(&monitor["x"]), number(&monitor["y"]), w / scale, h / scale)
}

/// Hyprland layers: the ones on top (2 and 3) and the ones below (0 and 1).
fn hypr_layers(layers: &Value) -> (Vec<Window>, Vec<Window>) {
    let (mut front, mut back) = (Vec::new(), Vec::new());
    for (_, monitor) in layers.as_object().into_iter().flatten() {
        for (level, list) in monitor["levels"].as_object().into_iter().flatten() {
            let level: i32 = level.parse().unwrap_or(0);
            for l in list.as_array().into_iter().flatten() {
                let Some(address) = l["address"].as_str() else { continue };
                let Ok(id) = u64::from_str_radix(address.trim_start_matches("0x"), 16) else { continue };
                let w = Window {
                    id,
                    pid: l["pid"].as_i64().filter(|p| *p > 0).unwrap_or(0) as Pid,
                    class: l["namespace"].as_str().unwrap_or_default().to_lowercase(),
                    title: String::new(),
                    rect: Rect::new(number(&l["x"]), number(&l["y"]), number(&l["w"]), number(&l["h"])),
                    focused: false,
                    layer: if level >= 2 { 1 } else { -1 },
                };
                if w.rect.w <= 0.0 || w.rect.h <= 0.0 {
                    continue;
                }
                if level >= 2 {
                    front.push((-level, w));
                } else {
                    back.push((-level, w));
                }
            }
        }
    }
    front.sort_by_key(|t| t.0);
    back.sort_by_key(|t| t.0);
    (front.into_iter().map(|t| t.1).collect(), back.into_iter().map(|t| t.1).collect())
}

/// Each window of sway: whether it is in view, whether it floats, and what it is.
fn sway_nodes(tree: &Value) -> Vec<(bool, bool, Window)> {
    let mut found: Vec<(bool, bool, Window)> = Vec::new();
    fn walk(node: &Value, floating: bool, out: &mut Vec<(bool, bool, Window)>) {
        if let Some(pid) = node["pid"].as_i64() {
            let class = node["app_id"].as_str().or_else(|| node["window_properties"]["class"].as_str()).unwrap_or_default();
            let r = &node["rect"];
            out.push((
                node["visible"].as_bool() != Some(false),
                floating,
                Window {
                    id: node["id"].as_u64().unwrap_or(0),
                    pid: pid.max(0) as Pid,
                    class: class.to_lowercase(),
                    title: node["name"].as_str().unwrap_or_default().to_string(),
                    rect: Rect::new(number(&r["x"]), number(&r["y"]), number(&r["width"]), number(&r["height"])),
                    focused: node["focused"].as_bool() == Some(true),
                    layer: 0,
                },
            ));
        }
        for child in node["nodes"].as_array().into_iter().flatten() {
            walk(child, floating, out);
        }
        for child in node["floating_nodes"].as_array().into_iter().flatten() {
            walk(child, true, out);
        }
    }
    walk(tree, false, &mut found);
    found
}

/// Sway windows in view: floating in front, the focused one first.
fn sway_windows(tree: &Value) -> Vec<Window> {
    let mut found: Vec<(bool, bool, Window)> = sway_nodes(tree).into_iter().filter(|(in_view, ..)| *in_view).collect();
    found.sort_by_key(|(_, floating, w)| (!floating, !w.focused));
    found.into_iter().map(|(.., w)| w).collect()
}

fn sway_every_window(tree: &Value) -> Vec<Window> {
    sway_nodes(tree).into_iter().map(|(.., w)| w).collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use serde_json::json;

    use super::*;

    #[test]
    fn a_locked_session_is_seen_on_its_monitors() {
        // Omarchy locked (Hyprland 0.56), and unlocked.
        let locked = json!([{"name": "DP-1", "solitaryBlockedBy": ["LOCK", "WINDOWED", "CANDIDATE"]}]);
        let open = json!([{"name": "DP-1", "solitaryBlockedBy": ["WINDOWED", "CANDIDATE"]}]);
        assert!(monitors_locked(&locked));
        assert!(!monitors_locked(&open));
        // A Hyprland without that field, or a weird response: unknown, so it does not count as locked.
        assert!(!monitors_locked(&json!([{"name": "DP-1"}])));
        assert!(!monitors_locked(&json!({"error": "x"})));
    }

    #[test]
    fn hyprland_gives_the_pixels_of_each_monitor_before_turning_it() {
        let monitors = json!([
            {"name": "eDP-1", "width": 2880, "height": 1800, "x": -1920, "y": 0, "scale": 1.5, "transform": 0},
            {"name": "DP-1", "width": 2560, "height": 1440, "x": 0, "y": -500, "scale": 1.0, "transform": 1}
        ]);
        assert_eq!(hypr_places(&monitors), [Rect::new(-1920.0, 0.0, 1920.0, 1200.0), Rect::new(0.0, -500.0, 1440.0, 2560.0)]);
        assert!(hypr_places(&json!({"error": "x"})).is_empty());
    }

    #[test]
    fn hyprland_clients_on_visible_workspaces_in_front_order() {
        let monitors = json!([{"name": "DP-1", "focused": true, "activeWorkspace": {"id": 1}, "specialWorkspace": {"id": 0}}]);
        let clients = json!([
            {"address": "0x10", "mapped": true, "hidden": false, "at": [0, 0], "size": [800, 900], "workspace": {"id": 1},
             "floating": false, "pinned": false, "fullscreen": 0, "class": "Alacritty", "title": "term", "pid": 11, "focusHistoryID": 1},
            {"address": "0x20", "mapped": true, "hidden": false, "at": [100, 100], "size": [300, 200], "workspace": {"id": 1},
             "floating": true, "pinned": false, "fullscreen": 0, "class": "org.gnome.Calculator", "title": "Calc", "pid": 22, "focusHistoryID": 2},
            {"address": "0x30", "mapped": true, "hidden": false, "at": [800, 0], "size": [800, 900], "workspace": {"id": 1},
             "floating": false, "pinned": false, "fullscreen": 0, "class": "chromium", "title": "web", "pid": 33, "focusHistoryID": 0},
            {"address": "0x40", "mapped": true, "hidden": false, "at": [0, 0], "size": [10, 10], "workspace": {"id": 2},
             "floating": false, "pinned": false, "fullscreen": 0, "class": "hidden", "title": "", "pid": 44, "focusHistoryID": 3}
        ]);
        let list = hypr_clients(&clients, &monitors);
        let ids: Vec<u64> = list.iter().map(|w| w.id).collect();
        assert_eq!(ids, vec![0x20, 0x30, 0x10]);
        assert!(list[1].focused);
        assert_eq!(list[0].class, "org.gnome.calculator");
        assert_eq!(list[0].rect, Rect::new(100.0, 100.0, 300.0, 200.0));
    }

    /// How Hyprland tells a workspace that only has a name, from 0.57 on.
    fn named(name: &str) -> Value {
        json!({"address": name, "type": "normal", "name": name})
    }

    #[test]
    fn hyprland_clients_on_workspaces_without_a_number() {
        let monitors = json!([
            {"name": "DP-1", "activeWorkspace": named("mail"), "specialWorkspace": named("special:keys")},
            {"name": "DP-2", "activeWorkspace": {"address": "3", "id": 3, "type": "normal", "name": "web"}, "specialWorkspace": named("")}
        ]);
        let clients = json!([
            {"address": "0x10", "workspace": named("mail"), "focusHistoryID": 0},
            {"address": "0x20", "workspace": named("special:keys"), "focusHistoryID": 1},
            {"address": "0x30", "workspace": {"address": "3", "id": 3, "type": "normal", "name": "web"}, "focusHistoryID": 2},
            // They are not showing: one of another workspace, and one that has none.
            {"address": "0x40", "workspace": named("special:chat"), "focusHistoryID": 3},
            {"address": "0x50", "workspace": named(""), "focusHistoryID": 4}
        ]);
        assert_eq!(hypr_clients(&clients, &monitors).iter().map(|w| w.id).collect::<Vec<_>>(), [0x10, 0x20, 0x30]);
    }

    #[test]
    fn a_column_scrolled_out_of_its_monitor_is_not_over_the_one_beside() {
        let mut monitors = json!([
            {"name": "DP-1", "x": 0, "y": 0, "width": 2560, "height": 1440, "scale": 1.0, "activeWorkspace": {"id": 1}},
            {"name": "DP-2", "x": 2560, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "activeWorkspace": {"id": 2}}
        ]);
        let window = |address: &str, workspace: i64, x: i64, history: i64, is_floating: bool| {
            json!({"address": address, "at": [x, 0], "size": [1000, 1000], "workspace": {"id": workspace}, "floating": is_floating,
                   "focusHistoryID": history})
        };
        // Of the scrolling layout of DP-1: a column with a part in sight and another one with nothing, used after the editor of DP-2.
        let columns = [window("0x10", 1, 2000, 0, false), window("0x20", 1, 3000, 1, false), window("0x30", 2, 2560, 2, false)];
        let at = |clients: &Value, monitors: &Value, x: f64| {
            hypr_clients(clients, monitors).iter().find(|w| w.rect.contains(Point::new(x, 500.0))).map(|w| w.id)
        };
        let clients = json!(columns);
        let seen = [2100.0, 2700.0, 3200.0].map(|x| at(&clients, &monitors, x));
        assert_eq!(seen, [Some(0x10), Some(0x30), Some(0x30)]);
        // A floating one is seen on both.
        let clients = json!([window("0x40", 1, 2000, 3, true), columns[2]]);
        assert_eq!(at(&clients, &monitors, 2700.0), Some(0x40));
        // With a single monitor they are as Hyprland says.
        monitors.as_array_mut().unwrap().truncate(1);
        assert_eq!(at(&json!(columns), &monitors, 3200.0), Some(0x20));
    }

    #[test]
    fn hyprland_layers_split_front_and_back() {
        let layers = json!({"DP-1": {"levels": {
            "0": [{"address": "0x1", "x": 0, "y": 0, "w": 1600, "h": 900, "namespace": "hyprpaper", "pid": 5}],
            "2": [{"address": "0x2", "x": 0, "y": 0, "w": 1600, "h": 26, "namespace": "waybar", "pid": 6}],
            "3": [{"address": "0x3", "x": 500, "y": 300, "w": 600, "h": 300, "namespace": "walker", "pid": 7}]
        }}});
        let (front, back) = hypr_layers(&layers);
        assert_eq!(front.iter().map(|w| w.class.as_str()).collect::<Vec<_>>(), vec!["walker", "waybar"]);
        assert_eq!(back[0].class, "hyprpaper");
        assert_eq!(back[0].layer, -1);
        assert_eq!(front[0].layer, 1);
    }

    #[test]
    fn sway_tree() {
        let tree = json!({"id": 1, "nodes": [{"id": 2, "type": "output", "nodes": [{"id": 3, "type": "workspace",
            "nodes": [{"id": 4, "pid": 100, "app_id": "Alacritty", "name": "t", "visible": true, "focused": false,
                       "rect": {"x": 0, "y": 0, "width": 960, "height": 1080}},
                      {"id": 5, "pid": 101, "app_id": null, "window_properties": {"class": "XTerm"}, "name": "x",
                       "visible": true, "focused": true, "rect": {"x": 960, "y": 0, "width": 960, "height": 1080}}],
            "floating_nodes": [{"id": 6, "pid": 102, "app_id": "pop", "name": "p", "visible": true, "focused": false,
                                "rect": {"x": 10, "y": 10, "width": 100, "height": 100}}]}]}]});
        let list = sway_windows(&tree);
        assert_eq!(list.iter().map(|w| w.id).collect::<Vec<_>>(), vec![6, 5, 4]);
        assert_eq!(list[1].class, "xterm");
    }

    #[test]
    fn a_workspace_that_is_not_showing_has_its_windows_too() {
        let tree = json!({"id": 1, "nodes": [{"id": 2, "type": "output", "nodes": [
            {"id": 3, "type": "workspace", "nodes": [{"id": 4, "pid": 100, "app_id": "foot", "visible": true}]},
            {"id": 5, "type": "workspace", "nodes": [{"id": 6, "pid": 101, "app_id": "Signal", "visible": false}]}]}]});
        let ids = |list: Vec<Window>| list.iter().map(|w| w.id).collect::<Vec<_>>();
        assert_eq!((ids(sway_windows(&tree)), ids(sway_every_window(&tree))), (vec![4], vec![4, 6]));
        let monitors = json!([{"name": "DP-1", "activeWorkspace": {"id": 1}, "specialWorkspace": {"id": 0}}]);
        let clients = json!([
            {"address": "0x10", "workspace": {"id": 1}, "class": "foot", "pid": 100, "focusHistoryID": 0},
            {"address": "0x20", "workspace": {"id": 2}, "class": "Signal", "pid": 101, "focusHistoryID": 1}
        ]);
        assert_eq!((ids(hypr_clients(&clients, &monitors)), ids(hypr_every_client(&clients))), (vec![0x10], vec![0x10, 0x20]));
    }

    #[test]
    fn the_program_with_the_keyboard_is_told_if_its_window_is_of_wayland() {
        let hypr = |xwayland: Value| hypr_on_wayland(&json!({"address": "0x10", "class": "chromium", "pid": 33, "xwayland": xwayland}));
        assert_eq!((hypr(json!(false)), hypr(json!(true)), hypr(json!(null))), (Some(33), None, None));
        assert_eq!(hypr_on_wayland(&json!({})), None, "no window has it");
        let sway = |shell: &str| {
            let with_it = json!({"id": 6, "pid": 101, "shell": shell, "focused": true});
            sway_on_wayland(&json!({"id": 1, "focused": false, "nodes": [{"id": 2, "focused": false, "nodes": [
                {"id": 4, "pid": 100, "shell": "xdg_shell", "focused": false}], "floating_nodes": [with_it]}]}))
        };
        assert_eq!((sway("xdg_shell"), sway("xwayland")), (Some(101), None));
        assert_eq!(sway_on_wayland(&json!({"id": 1, "nodes": [{"id": 3, "type": "workspace", "focused": true}]})), None);
    }

    #[test]
    fn a_window_goes_to_another_monitor_as_each_hyprland_says_it() {
        let monitor = json!({"name": "DP-1", "activeWorkspace": {"id": 4, "name": "web"}});
        assert_eq!(
            hypr_to_output(true, 0x5a, &monitor),
            "dispatch hl.dsp.window.move({ window = \"address:0x5a\", monitor = \"DP-1\", follow = true })"
        );
        // The classic one takes it to the workspace that is showing there. One that only has a name has no number to say.
        assert_eq!(hypr_to_output(false, 0x5a, &monitor), "dispatch movetoworkspace 4,address:0x5a");
        let named = json!({"name": "DP-2", "activeWorkspace": {"id": -1337, "name": "mail"}});
        assert_eq!(hypr_to_output(false, 0x5a, &named), "dispatch movetoworkspace name:mail,address:0x5a");
    }

    /// What Hyprland is asked for after the move of the window 0x5a to DP-1, if this is its answer and it leaves the window like
    /// this. There is one of 2560x1440 beside it, at `other`.
    fn after_the_move(lua: bool, answer: &str, window: &Value, other: i64) -> Result<Vec<String>, String> {
        after_the_move_to(&json!({"id": 4}), lua, answer, window, other)
    }

    /// The same, if DP-1 shows this workspace.
    fn after_the_move_to(showing: &Value, lua: bool, answer: &str, window: &Value, other: i64) -> Result<Vec<String>, String> {
        let x = if other == 0 { 2560 } else { 0 };
        let monitors = json!([
            {"name": "DP-1", "x": x, "y": 0, "width": 1920, "height": 1080, "scale": 1.5, "transform": 0, "activeWorkspace": showing},
            {"name": "DP-2", "x": other, "y": 0, "width": 2560, "height": 1440, "scale": 1.0, "transform": 0, "activeWorkspace": {"id": 1}}
        ]);
        let another = json!({"address": "0x10", "workspace": {"id": 1}, "at": [0, 0], "size": [600, 400], "floating": true});
        let asked = RefCell::new(Vec::new());
        let ask = |request: &str| {
            Ok(match request {
                "j/monitors" => monitors.to_string(),
                "j/clients" => json!([another, window]).to_string(),
                _ => {
                    asked.borrow_mut().push(request.to_string());
                    if asked.borrow().len() == 1 { answer.to_string() } else { "ok".to_string() }
                }
            })
        };
        hypr_move(&ask, lua, 0x5a, "DP-1")?;
        Ok(asked.into_inner().split_off(1))
    }

    fn window(workspace: i64, at: [i64; 2], size: [i64; 2], is_floating: bool) -> Value {
        json!({"address": "0x5a", "workspace": {"id": workspace}, "at": at, "size": size, "floating": is_floating})
    }

    #[test]
    fn a_floating_window_does_not_end_out_of_a_smaller_monitor() {
        // From the one of 2560x1440, on its left.
        let after = |at: [i64; 2], is_floating: bool| after_the_move(false, "ok", &window(4, at, [600, 400], is_floating), 0);
        assert_eq!(after([4360, 900], true), Ok(vec!["dispatch movewindowpixel exact 2900 160,address:0x5a".into()]));
        // The one that was in the middle there has a corner in sight here, and there is no other monitor with more of it.
        assert_eq!(after([3540, 520], true), Ok(vec!["dispatch movewindowpixel exact 2900 160,address:0x5a".into()]));
        // It stays where Hyprland leaves it if it can be seen, and a tiled one always.
        assert_eq!(after([2700, 100], true), Ok(vec![]));
        assert_eq!(after([4360, 900], false), Ok(vec![]));
    }

    #[test]
    fn a_floating_window_does_not_end_with_most_of_it_on_the_monitor_beside() {
        // Its middle is on DP-1: for Hyprland it is there already.
        let window = window(4, [800, 300], [800, 700], true);
        assert_eq!(after_the_move(false, "ok", &window, 1280), Ok(vec!["dispatch movewindowpixel exact 240 10,address:0x5a".into()]));
        assert_eq!(
            after_the_move(true, "ok", &window, 1280),
            Ok(vec!["dispatch hl.dsp.window.move({ window = \"address:0x5a\", x = 240, y = 10 })".into()])
        );
    }

    #[test]
    fn a_floating_window_too_big_for_the_monitor_ends_as_big_as_it() {
        // It covers the whole of DP-1, and still most of it is on the one beside.
        let window = window(4, [0, 0], [2600, 700], true);
        assert_eq!(
            after_the_move(false, "ok", &window, 1280),
            Ok(vec![
                "dispatch resizewindowpixel exact 1280 700,address:0x5a".into(),
                "dispatch movewindowpixel exact 0 10,address:0x5a".into()
            ])
        );
        assert_eq!(
            after_the_move(true, "ok", &window, 1280),
            Ok(vec![
                "dispatch hl.dsp.window.resize({ window = \"address:0x5a\", x = 1280, y = 700 })".into(),
                "dispatch hl.dsp.window.move({ window = \"address:0x5a\", x = 0, y = 10 })".into()
            ])
        );
    }

    #[test]
    fn a_window_of_the_workspace_that_shows_there_does_not_fail_to_go() {
        let answer = "Not moving to workspace because it didn't change.";
        // It is of that workspace, but it is seen on the other monitor.
        let floating = window(4, [2000, 200], [600, 400], true);
        assert_eq!(after_the_move(false, answer, &floating, 1280), Ok(vec!["dispatch movewindowpixel exact 340 160,address:0x5a".into()]));
        assert_eq!(after_the_move(false, answer, &window(4, [0, 0], [1280, 720], false), 1280), Ok(vec![]));
        // And one that has not gone is told.
        assert_eq!(after_the_move(false, answer, &window(1, [2000, 200], [600, 400], true), 1280), Err(format!("hyprland: {answer}")));
    }

    #[test]
    fn a_window_goes_to_a_workspace_without_a_number_too() {
        let of = |workspace: Value| {
            json!({"address": "0x5a", "workspace": workspace, "at": [2000, 200], "size": [600, 400], "floating": true})
        };
        assert_eq!(
            after_the_move_to(&named("mail"), true, "ok", &of(named("mail")), 1280),
            Ok(vec!["dispatch hl.dsp.window.move({ window = \"address:0x5a\", x = 340, y = 160 })".into()])
        );
        assert_eq!(after_the_move_to(&named("mail"), true, "no", &of(named("chat")), 1280), Err("hyprland: no".into()));
    }

    #[test]
    fn the_hyprland_that_misses_changes_is_known_by_its_number() {
        for (version, misses) in [
            // 0.41 only tells its tag.
            (json!({"branch": "", "tag": "v0.41.2"}), true),
            (json!({"version": "0.53.3", "tag": "v0.53.3"}), true),
            (json!({"version": "0.55.2", "tag": "v0.55.0-31-g1a2b3c4"}), true),
            (json!({"version": "0.56.0", "tag": "unknown"}), false),
            (json!({"version": "0.57.2", "tag": "v0.57.2"}), false),
            (json!({"version": "1.0.0"}), false),
            // Without a number, the one that costs least if it is wrong.
            (json!({"version": "unknown"}), true),
            (json!({}), true),
        ] {
            assert_eq!(hypr_misses_changes(&version), misses, "{version}");
        }
        assert!(!Compositor::Other.misses_changes());
    }

    #[test]
    fn commands_become_lua_strings() {
        assert_eq!(lua_string("foot"), "\"foot\"");
        assert_eq!(
            lua_string("env XDG_DATA_HOME='/tmp/a b' '/x/app' write"),
            "\"env XDG_DATA_HOME='/tmp/a b' '/x/app' write\""
        );
        assert_eq!(lua_string("sh -c \"echo \\\"hola\\\"\""), "\"sh -c \\\"echo \\\\\\\"hola\\\\\\\"\\\"\"");
        assert_eq!(lua_string("a\nb\tc"), "\"a\\010b\\009c\"");
        assert_eq!(lua_string("ñandú ]] €"), "\"ñandú ]] €\"");
    }
}
