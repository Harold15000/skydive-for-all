//! Is the user doing something? Uses ext-idle-notify-v1, the notification protocol used by hypridle: it tracks keyboard
//! and mouse activity, from this computer or from another one (LAN Mouse), without saying what it was.
//!
//! - `listen`: for the steps of a guide that are done with the keyboard, which the app cannot see otherwise.
//! - `wait_idle`: before taking over a foreign desktop in tests. A session inhibitor (such as a video playing) counts as
//!   activity: watching only the pointer misses users who are typing or reading.

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::{ext_idle_notification_v1, ext_idle_notifier_v1};

use super::shm::dispatch_for;
use crate::core::clock::now_ms;

/// Without input for this long, what the user was doing has ended.
const BURST_MS: u32 = 100;
/// While they go on, it is told this often. By then, what the app hears of the same by other means has arrived too.
const TELL_MS: f64 = 150.0;

#[derive(Default)]
struct State {
    idled: bool,
    /// When what the user does now began, until it is told that it ended.
    began: Option<f64>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(State: ignore wl_seat::WlSeat);
delegate_noop!(State: ext_idle_notifier_v1::ExtIdleNotifierV1);

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => state.idled = true,
            ext_idle_notification_v1::Event::Resumed => {
                state.idled = false;
                state.began.get_or_insert_with(now_ms);
            }
            _ => {}
        }
    }
}

/// While `go_on`, calls `active` when the user does something, and again while they go on, with when it began. Before that,
/// `at_rest`, once, when they are still for the first time: what they were already doing is not told.
pub fn listen(go_on: &dyn Fn() -> bool, at_rest: &dyn Fn(), active: &mut dyn FnMut(f64)) -> Result<(), String> {
    let conn = super::connect()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| format!("wayland: {e}"))?;
    let qh = queue.handle();
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=7, ()).map_err(|_| "there is no Wayland seat".to_string())?;
    let notifier: ext_idle_notifier_v1::ExtIdleNotifierV1 =
        globals.bind(&qh, 1..=2, ()).map_err(|_| "the compositor does not report idle time (ext-idle-notify)".to_string())?;
    // Since version 2, the input alone, whatever inhibits the idle state.
    let _notification = if notifier.version() >= 2 {
        notifier.get_input_idle_notification(BURST_MS, &seat, &qh, ())
    } else {
        notifier.get_idle_notification(BURST_MS, &seat, &qh, ())
    };
    let mut state = State::default();
    let mut has_rested = false;
    while go_on() {
        dispatch_for(&mut queue, &mut state, 50.0)?;
        if state.idled && !has_rested {
            has_rested = true;
            at_rest();
        }
        let Some(began) = state.began else { continue };
        let tell_at = now_ms() + TELL_MS;
        while !state.idled && now_ms() < tell_at {
            dispatch_for(&mut queue, &mut state, tell_at - now_ms())?;
        }
        if state.idled {
            state.began = None;
        }
        active(began);
    }
    Ok(())
}

/// Waits until the user has been idle for `seconds`, counted from now. Returns `Ok(true)` as soon as that condition
/// is met; returns `Ok(false)` if it is not met within `seconds` + 5 s (the user is active).
pub fn wait_idle(seconds: f64) -> Result<bool, String> {
    let conn = super::connect()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| format!("wayland: {e}"))?;
    let qh = queue.handle();
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=7, ()).map_err(|_| "there is no Wayland seat".to_string())?;
    let notifier: ext_idle_notifier_v1::ExtIdleNotifierV1 =
        globals.bind(&qh, 1..=1, ()).map_err(|_| "the compositor does not report idle time (ext-idle-notify)".to_string())?;
    let ms = (seconds * 1000.0).clamp(1000.0, 3_600_000.0) as u32;
    let _notification = notifier.get_idle_notification(ms, &seat, &qh, ());
    let mut state = State::default();
    let deadline = now_ms() + f64::from(ms) + 5000.0;
    loop {
        queue.dispatch_pending(&mut state).map_err(|e| format!("wayland: {e}"))?;
        if state.idled {
            return Ok(true);
        }
        let left = deadline - now_ms();
        if left <= 0.0 {
            return Ok(false);
        }
        let sent = super::shm::flush(conn.flush())?;
        let Some(guard) = queue.prepare_read() else { continue };
        let ready = {
            let fd = guard.connection_fd();
            let flags = if sent { PollFlags::IN } else { PollFlags::IN | PollFlags::OUT };
            let mut fds = [PollFd::new(&fd, flags)];
            let left = left as i64;
            let timeout = Timespec { tv_sec: left / 1000, tv_nsec: (left % 1000) * 1_000_000 };
            match poll(&mut fds, Some(&timeout)) {
                Ok(_) => !fds[0].revents().is_empty(),
                Err(rustix::io::Errno::INTR) => false,
                Err(e) => return Err(format!("wayland: {e}")),
            }
        };
        if ready {
            super::shm::read_events(guard)?;
        } else {
            drop(guard);
        }
    }
}
