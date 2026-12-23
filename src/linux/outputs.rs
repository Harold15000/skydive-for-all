//! The monitors, as the compositor announces them: name, place, size, scale and which way up they are. A thread listens all the
//! time, so the list is always the one of now and asking for it costs nothing. The captures and the marks, each in its own
//! connection, find their monitor with this too.

use std::sync::{Arc, Mutex};

use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_output::{self, Transform};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_dispatch, delegate_noop};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};

use crate::core::clock::sleep_ms;
use crate::core::geometry::Rect;
use crate::core::screens::Monitor;

/// How long to wait before listening again if the connection is lost.
const RETRY_MS: f64 = 1_000.0;

/// What the compositor says of a monitor.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    name: Option<String>,
    model: String,
    /// Logical position and size (xdg-output): those of the windows and the pointer.
    logical: Option<(i32, i32, i32, i32)>,
    /// The same without xdg-output: position, and the mode divided by the scale.
    position: (i32, i32),
    /// The pixels of the panel, before it is turned.
    mode: (i32, i32),
    pub scale: i32,
    pub transform: Transform,
}

impl Default for Facts {
    fn default() -> Facts {
        Facts {
            name: None,
            model: String::new(),
            logical: None,
            position: (0, 0),
            mode: (0, 0),
            scale: 1,
            transform: Transform::Normal,
        }
    }
}

/// It is on its side.
pub fn is_sideways(transform: Transform) -> bool {
    matches!(transform, Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270)
}

impl Facts {
    /// None while it is off or has not said everything yet. `global` is its number for the compositor, for those that give no
    /// names; with xdg-output, the place comes from there.
    fn monitor(&self, global: u32, has_xdg: bool) -> Option<Monitor> {
        let id = self.name.clone().unwrap_or_else(|| format!("output-{global}"));
        let model = Some(self.model.trim()).filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("unknown"));
        let (width, height) = if is_sideways(self.transform) { (self.mode.1, self.mode.0) } else { self.mode };
        let rect = if has_xdg {
            let (x, y, w, h) = self.logical?;
            Rect::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h))
        } else {
            let s = f64::from(self.scale.max(1));
            Rect::new(f64::from(self.position.0), f64::from(self.position.1), f64::from(width) / s, f64::from(height) / s)
        };
        if rect.is_empty() || width <= 0 || height <= 0 {
            return None;
        }
        let scale = (f64::from(width) / rect.w * 1000.0).round() / 1000.0;
        Some(Monitor { name: model.map_or_else(|| id.clone(), str::to_string), id, rect, width: width as u32, height: height as u32, scale })
    }
}

pub struct Output {
    global: u32,
    pub output: wl_output::WlOutput,
    xdg: Option<zxdg_output_v1::ZxdgOutputV1>,
    /// What is arriving, and what holds since the last time it was complete.
    next: Facts,
    pub facts: Facts,
}

impl Output {
    pub fn monitor(&self) -> Option<Monitor> {
        self.facts.monitor(self.global, self.xdg.is_some())
    }
}

/// The monitors of a connection.
#[derive(Default)]
pub struct Outputs {
    pub all: Vec<Output>,
    xdg: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
}

impl Outputs {
    /// Asks for the ones there are. What they are like is known after two round trips.
    pub fn bind<D>(globals: &GlobalList, qh: &QueueHandle<D>) -> Outputs
    where
        D: Dispatch<wl_output::WlOutput, u32> + Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> + Dispatch<zxdg_output_manager_v1::ZxdgOutputManagerV1, ()> + 'static,
    {
        let mut outputs = Outputs { all: Vec::new(), xdg: globals.bind(qh, 1..=3, ()).ok() };
        let listed: Vec<(u32, u32)> = globals.contents().with_list(|list| {
            list.iter().filter(|g| g.interface == wl_output::WlOutput::interface().name).map(|g| (g.name, g.version)).collect()
        });
        for (global, version) in listed {
            outputs.add(globals.registry(), global, version, qh);
        }
        outputs
    }

    fn add<D>(&mut self, registry: &wl_registry::WlRegistry, global: u32, version: u32, qh: &QueueHandle<D>)
    where
        D: Dispatch<wl_output::WlOutput, u32> + Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> + 'static,
    {
        let output: wl_output::WlOutput = registry.bind(global, version.min(4), qh, global);
        let xdg = self.xdg.as_ref().map(|x| x.get_xdg_output(&output, qh, global));
        self.all.push(Output { global, output, xdg, next: Facts::default(), facts: Facts::default() });
    }

    /// One is plugged in or goes.
    pub fn registry_event<D>(&mut self, registry: &wl_registry::WlRegistry, event: &wl_registry::Event, qh: &QueueHandle<D>)
    where
        D: Dispatch<wl_output::WlOutput, u32> + Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> + 'static,
    {
        match event {
            wl_registry::Event::Global { name, interface, version } if interface == wl_output::WlOutput::interface().name => {
                self.add(registry, *name, *version, qh);
            }
            wl_registry::Event::GlobalRemove { name } => {
                let (gone, kept) = std::mem::take(&mut self.all).into_iter().partition(|o| o.global == *name);
                self.all = kept;
                for gone in gone {
                    if let Some(xdg) = gone.xdg {
                        xdg.destroy();
                    }
                    if gone.output.version() >= 3 {
                        gone.output.release();
                    }
                }
            }
            _ => {}
        }
    }

    pub fn named(&self, id: &str) -> Option<&Output> {
        self.all.iter().find(|o| o.monitor().is_some_and(|m| m.id == id))
    }

    fn change(&mut self, global: u32, change: impl FnOnce(&mut Output)) {
        if let Some(o) = self.all.iter_mut().find(|o| o.global == global) {
            change(o);
        }
    }
}

impl<D> Dispatch<wl_output::WlOutput, u32, D> for Outputs
where
    D: Dispatch<wl_output::WlOutput, u32> + AsMut<Outputs>,
{
    fn event(state: &mut D, proxy: &wl_output::WlOutput, event: wl_output::Event, global: &u32, _: &Connection, _: &QueueHandle<D>) {
        // They come together, and «done» closes them. The first version does not say it.
        let is_complete = matches!(event, wl_output::Event::Done) || proxy.version() < 2;
        state.as_mut().change(*global, |o| {
            match event {
                wl_output::Event::Geometry { x, y, model, transform, .. } => {
                    o.next.position = (x, y);
                    o.next.model = model;
                    if let WEnum::Value(t) = transform {
                        o.next.transform = t;
                    }
                }
                wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, .. } if flags.contains(wl_output::Mode::Current) => {
                    o.next.mode = (width, height);
                }
                wl_output::Event::Scale { factor } => o.next.scale = factor,
                wl_output::Event::Name { name } => o.next.name = Some(name),
                _ => {}
            }
            if is_complete {
                o.facts = o.next.clone();
            }
        });
    }
}

impl<D> Dispatch<zxdg_output_v1::ZxdgOutputV1, u32, D> for Outputs
where
    D: Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> + AsMut<Outputs>,
{
    fn event(state: &mut D, _: &zxdg_output_v1::ZxdgOutputV1, event: zxdg_output_v1::Event, global: &u32, _: &Connection, _: &QueueHandle<D>) {
        state.as_mut().change(*global, |o| match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                let l = o.next.logical.get_or_insert((0, 0, 0, 0));
                (l.0, l.1) = (x, y);
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                let l = o.next.logical.get_or_insert((0, 0, 0, 0));
                (l.2, l.3) = (width, height);
            }
            zxdg_output_v1::Event::Name { name } if o.next.name.is_none() => o.next.name = Some(name),
            zxdg_output_v1::Event::Done => o.facts = o.next.clone(),
            _ => {}
        });
    }
}

/// The connection of the thread that listens.
struct Listener {
    outputs: Outputs,
}

impl AsMut<Outputs> for Listener {
    fn as_mut(&mut self) -> &mut Outputs {
        &mut self.outputs
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Listener {
    fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, _: &GlobalListContents, _: &Connection, qh: &QueueHandle<Self>) {
        state.outputs.registry_event(registry, &event, qh);
    }
}

delegate_noop!(Listener: zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_dispatch!(Listener: [wl_output::WlOutput: u32] => Outputs);
delegate_dispatch!(Listener: [zxdg_output_v1::ZxdgOutputV1: u32] => Outputs);

/// The list of now, as the compositor gives it.
pub type Listening = Arc<Mutex<Vec<Monitor>>>;

fn publish(list: &Listening, outputs: &Outputs) {
    *list.lock().unwrap_or_else(|e| e.into_inner()) = outputs.all.iter().filter_map(Output::monitor).collect();
}

fn open() -> Result<(EventQueue<Listener>, Listener), String> {
    let conn = super::connect()?;
    let (globals, mut queue): (GlobalList, EventQueue<Listener>) = registry_queue_init(&conn).map_err(|e| format!("wayland: {e}"))?;
    let mut state = Listener { outputs: Outputs::bind(&globals, &queue.handle()) };
    for _ in 0..2 {
        queue.roundtrip(&mut state).map_err(|e| format!("wayland: {e}"))?;
    }
    Ok((queue, state))
}

/// Listens from now on, on a thread of its own. When it returns, the list already has the ones there are.
pub fn listen() -> Result<Listening, String> {
    let list = Listening::default();
    let mut opened = Some(open()?);
    if let Some((_, state)) = &opened {
        publish(&list, &state.outputs);
    }
    let shared = list.clone();
    let run = move || {
        loop {
            let Some((mut queue, mut state)) = opened.take().or_else(|| open().ok()) else {
                sleep_ms(RETRY_MS);
                continue;
            };
            publish(&shared, &state.outputs);
            while queue.blocking_dispatch(&mut state).is_ok() {
                publish(&shared, &state.outputs);
            }
            sleep_ms(RETRY_MS);
        }
    };
    std::thread::Builder::new().name("monitors".into()).spawn(run).map_err(|e| format!("monitors: {e}"))?;
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            name: Some("DP-1".into()),
            model: "DELL U2720Q".into(),
            logical: Some((-2048, 100, 2048, 1152)),
            position: (-2048, 100),
            mode: (2560, 1440),
            scale: 2,
            ..Facts::default()
        }
    }

    #[test]
    fn a_monitor_has_the_place_of_the_windows_and_its_own_pixels() {
        let m = facts().monitor(41, true).unwrap();
        assert_eq!((m.id.as_str(), m.name.as_str()), ("DP-1", "DELL U2720Q"));
        assert_eq!(m.rect, Rect::new(-2048.0, 100.0, 2048.0, 1152.0));
        // The whole scale (2) is only an approximation of the real one.
        assert_eq!((m.width, m.height, m.scale), (2560, 1440, 1.25));
        let odd = Facts { logical: Some((0, 0, 1138, 640)), mode: (1366, 768), ..facts() };
        assert_eq!(odd.monitor(41, true).unwrap().scale, 1.2);
    }

    #[test]
    fn one_on_its_side_is_taller_than_wide() {
        let turned = Facts { logical: Some((0, 0, 1080, 1920)), mode: (1920, 1080), transform: Transform::_90, ..facts() };
        let m = turned.monitor(41, true).unwrap();
        assert_eq!((m.width, m.height, m.scale), (1080, 1920, 1.0));
        assert_eq!(m.rect, Rect::new(0.0, 0.0, 1080.0, 1920.0));
        let upside_down = Facts { transform: Transform::_180, ..facts() }.monitor(41, true).unwrap();
        assert_eq!((upside_down.width, upside_down.height), (2560, 1440));
    }

    #[test]
    fn without_xdg_output_or_names_it_is_worked_out() {
        let old = Facts { name: None, model: "Unknown".into(), logical: None, ..facts() };
        let m = old.monitor(41, false).unwrap();
        assert_eq!((m.id.as_str(), m.name.as_str()), ("output-41", "output-41"));
        assert_eq!(m.rect, Rect::new(-2048.0, 100.0, 1280.0, 720.0));
        assert_eq!((m.width, m.height, m.scale), (2560, 1440, 2.0));
        let turned = Facts { transform: Transform::_270, ..old };
        assert_eq!(turned.monitor(41, false).unwrap().rect, Rect::new(-2048.0, 100.0, 720.0, 1280.0));
    }

    #[test]
    fn one_that_has_not_said_everything_yet_does_not_count() {
        // Just plugged in: its place is still to come.
        assert_eq!(Facts { logical: None, ..facts() }.monitor(41, true), None);
        assert_eq!(Facts { logical: Some((-2048, 100, 0, 0)), ..facts() }.monitor(41, true), None);
        // Off: it has no mode.
        assert_eq!(Facts { mode: (0, 0), logical: None, ..facts() }.monitor(41, false), None);
        assert_eq!(Facts::default().monitor(41, true), None);
    }
}
