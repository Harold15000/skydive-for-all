//! Who comes in. The page itself knows nothing and anybody of this computer can ask for it; to see or change something it
//! needs a key, and the key is given for a ticket that only the app hands out: random, good once and only for two minutes.
//!
//! What it stands against:
//! - a web page that sends requests here: the `Origin` has to be this address, the body JSON and the key in a header of its
//!   own, which a page of another site cannot send without a permission that is never given;
//! - a name of the attacker that leads to 127.0.0.1 (DNS rebinding): the `Host` has to be the address, not a name;
//! - other programs on other ports of 127.0.0.1: there are no cookies, which are shared between ports;
//! - the history of the browser: the ticket goes after the `#`, which is not sent, and is worth nothing once used;
//! - another user of the computer who reads the arguments of the programs: on Linux, whoever uses a ticket has to be the
//!   user of the app;
//! - another user of the computer who had this port before, and left something of theirs for it in the browser of this one:
//!   it is another port each time the app starts;
//! - whoever takes the port when the app closes, with a window still open: the app shows a seal in every answer, and
//!   without it the page says nothing more.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

use crate::core::clock::now_ms;
use crate::http::{Method, Request};

/// The header with the key of a window, in what it asks.
pub const KEY: &str = "X-Panel-Key";
/// The header with the seal of the app, in what a window gets. The window never sends it.
pub const SEAL: &str = "X-Panel-Seal";
const TICKET_MS: f64 = 120_000.0;
const MOST_TICKETS: usize = 8;
const MOST_WINDOWS: usize = 8;
/// A window that has said nothing for this long is not there. The page asks again as soon as it gets an answer.
const SILENCE_MS: f64 = 3000.0;

/// Why somebody stays outside: the status and a fixed code.
pub type Refusal = (u16, &'static str);

struct Ticket {
    text: String,
    until: f64,
}

struct Window {
    key: String,
    seal: String,
    /// They are counted as they come in: the highest is the one in front of the user.
    number: u64,
    heard: f64,
    /// Requests that are waiting for something new.
    waiting: usize,
}

#[derive(Default)]
struct Keys {
    tickets: Vec<Ticket>,
    windows: Vec<Window>,
    entered: u64,
    /// The last tickets that brought a window. They are worth nothing now.
    used: Vec<String>,
}

pub struct Door {
    /// None yet, with 0.
    port: AtomicU16,
    keys: Mutex<Keys>,
    came_in: Condvar,
}

/// Compares without stopping at the first difference.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn random() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("no randomness for the panel: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The value of a header that has to come once at most. `Err` if it comes twice: the two ends could read different ones.
fn header<'a>(request: &'a Request, name: &'static str) -> Result<Option<&'a str>, Refusal> {
    let mut found = request.headers(name);
    let first = found.next();
    if found.next().is_some() { Err((400, "header")) } else { Ok(first) }
}

impl Door {
    pub fn new() -> Door {
        Door { port: AtomicU16::new(0), keys: Mutex::new(Keys::default()), came_in: Condvar::new() }
    }

    /// Where it is, before anybody can come.
    pub fn open_at(&self, port: u16) {
        self.port.store(port, Ordering::SeqCst);
    }

    fn port(&self) -> u16 {
        self.port.load(Ordering::SeqCst)
    }

    fn lock(&self) -> MutexGuard<'_, Keys> {
        self.keys.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The only address where the panel is, as a browser says it.
    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port())
    }

    /// An address that opens the panel once, for the window that the app is about to open.
    pub fn invitation(&self) -> Result<String, String> {
        let text = random()?;
        let now = now_ms();
        let mut k = self.lock();
        k.tickets.retain(|t| t.until > now);
        if k.tickets.len() >= MOST_TICKETS {
            k.tickets.remove(0);
        }
        k.tickets.push(Ticket { text: text.clone(), until: now + TICKET_MS });
        Ok(format!("{}/panel#{text}", self.address()))
    }

    /// Whatever it asks for, where it comes from: this address, from its own page or from nowhere.
    pub fn check_origin(&self, request: &Request, is_the_page: bool) -> Result<(), Refusal> {
        if header(request, "Host")? != Some(&self.address()["http://".len()..]) {
            return Err((403, "host"));
        }
        let own = self.address();
        let origin = header(request, "Origin")?;
        if origin.is_some_and(|o| o != own) || (request.method() == Method::Post && origin.is_none()) {
            return Err((403, "origin"));
        }
        // Browsers say who asks. Anybody can lead the user to the page, which is empty without a ticket; nothing else is
        // for others.
        let site = header(request, "Sec-Fetch-Site")?;
        let opened = is_the_page && header(request, "Sec-Fetch-Mode")? == Some("navigate") && header(request, "Sec-Fetch-Dest")? == Some("document");
        if site.is_some_and(|s| s != "same-origin" && s != "none") && !opened {
            return Err((403, "site"));
        }
        if request.method() == Method::Post {
            let kind = header(request, "Content-Type")?.map(|k| k.split(';').next().unwrap_or("").trim().to_lowercase());
            if kind.as_deref() != Some("application/json") {
                return Err((415, "type"));
            }
        }
        Ok(())
    }

    /// The key and the seal of a new window, for a ticket, which is over with that. Another user who has read it does not get
    /// them, nor leaves the window of this one outside.
    pub fn enter(&self, ticket: &str, peer: SocketAddr) -> Result<(String, String), Refusal> {
        let now = now_ms();
        let find = |k: &Keys| k.tickets.iter().position(|t| same(&t.text, ticket) && t.until > now).ok_or((401, "ticket"));
        find(&self.lock())?;
        if !is_the_user(peer, self.port()) {
            return Err((401, "ticket"));
        }
        let new = || random().map_err(|_| (500, "random"));
        let (key, seal) = (new()?, new()?);
        let mut k = self.lock();
        let at = find(&k)?;
        let used = k.tickets.remove(at).text;
        if k.windows.len() >= MOST_WINDOWS {
            let quiet = (0..k.windows.len()).min_by(|&a, &b| k.windows[a].heard.total_cmp(&k.windows[b].heard));
            quiet.map(|i| k.windows.remove(i));
        }
        if k.used.len() >= MOST_TICKETS {
            k.used.remove(0);
        }
        k.used.push(used);
        k.entered += 1;
        let number = k.entered;
        k.windows.push(Window { key: key.clone(), seal: seal.clone(), number, heard: now, waiting: 0 });
        self.came_in.notify_all();
        Ok((key, seal))
    }

    /// The number of the window that asks, and its seal. It is there from now on.
    pub fn who(&self, request: &Request) -> Result<(u64, String), Refusal> {
        let key = header(request, KEY)?.unwrap_or("");
        let mut k = self.lock();
        // All of them are compared, so that the time does not say how close it was.
        let found = k.windows.iter().enumerate().fold(None, |found, (i, w)| if same(&w.key, key) { Some(i) } else { found });
        let window = found.map(|i| &mut k.windows[i]).ok_or((401, "key"))?;
        window.heard = now_ms();
        Ok((window.number, window.seal.clone()))
    }

    /// A newer window has come in: the settings are there.
    pub fn is_old(&self, number: u64) -> bool {
        self.lock().windows.iter().any(|w| w.number > number)
    }

    /// While a window waits for something new it is there, however long that takes.
    pub fn waiting<T>(&self, number: u64, wait: impl FnOnce() -> T) -> T {
        let count = |by: isize| {
            if let Some(w) = self.lock().windows.iter_mut().find(|w| w.number == number) {
                w.waiting = w.waiting.saturating_add_signed(by);
                w.heard = now_ms();
            }
        };
        count(1);
        let answer = wait();
        count(-1);
        answer
    }

    /// Whether the user has a window of the settings.
    pub fn is_open(&self) -> bool {
        let now = now_ms();
        self.lock().windows.iter().any(|w| w.waiting > 0 || now - w.heard < SILENCE_MS)
    }

    /// How many windows have come in since the start.
    pub fn entered(&self) -> u64 {
        self.lock().entered
    }

    /// Whether a window has come in with this invitation.
    pub fn came_with(&self, invitation: &str) -> bool {
        self.lock().used.iter().any(|ticket| invitation.ends_with(ticket.as_str()))
    }

    /// Waits until another window comes in, `ms` at most, or until `give_up`.
    pub fn wait_entered(&self, before: u64, ms: f64, give_up: &dyn Fn() -> bool) -> bool {
        let until = now_ms() + ms;
        let mut k = self.lock();
        while k.entered <= before {
            let left = until - now_ms();
            if left <= 0.0 || give_up() {
                return false;
            }
            let step = Duration::from_millis(left.min(200.0).ceil() as u64);
            k = self.came_in.wait_timeout(k, step).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        }
        true
    }

    /// The tickets are over: tests do not wait two minutes.
    #[cfg(test)]
    pub fn expire(&self) {
        for t in &mut self.lock().tickets {
            t.until = 0.0;
        }
    }
}

/// Whether the other end of a connection to `port` belongs to the user of the app.
#[cfg(target_os = "linux")]
fn is_the_user(peer: SocketAddr, port: u16) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(me) = std::fs::metadata("/proc/self") else { return false };
    let tables = ["/proc/net/tcp", "/proc/net/tcp6"].map(|path| std::fs::read_to_string(path).unwrap_or_default());
    // Without tables there is nothing to look at.
    tables.iter().all(String::is_empty) || tables.iter().find_map(|t| owner(t, peer.port(), port)) == Some(me.uid())
}

/// On the others, the arguments of a program are not for other users, or the address does not go in them.
#[cfg(not(target_os = "linux"))]
fn is_the_user(_peer: SocketAddr, _port: u16) -> bool {
    true
}

/// The user of the connection from one port of 127.0.0.1 to another, in the table of the system.
#[cfg(target_os = "linux")]
fn owner(table: &str, from: u16, to: u16) -> Option<u32> {
    let home = format!("{:08X}", u32::from_ne_bytes([127, 0, 0, 1]));
    let is_at = |field: &str, port: u16| field.split_once(':').is_some_and(|(ip, p)| ip.ends_with(&home) && u16::from_str_radix(p, 16) == Ok(port));
    // The table can have thousands of lines, and only a few with that port.
    let near = format!(":{from:04X} ");
    table.lines().skip(1).filter(|line| line.contains(&near)).find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        (fields.len() > 7 && is_at(fields[1], from) && is_at(fields[2], to)).then(|| fields[7].parse().ok())?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ticket_is_good_once_and_only_for_a_while() {
        let door = Door::new();
        let ticket = |door: &Door| door.invitation().unwrap().split_once('#').unwrap().1.to_string();
        let enter = |ticket: &str| door.enter(ticket, ([127, 0, 0, 1], 1).into());
        let first = ticket(&door);
        assert_eq!(first.len(), 64);
        assert_ne!(first, ticket(&door));
        assert!(enter("").is_err() && enter(&first[1..]).is_err());
        door.expire();
        assert_eq!(enter(&first), Err((401, "ticket")));
        // With too many, the oldest are forgotten.
        let old = ticket(&door);
        for _ in 0..MOST_TICKETS {
            ticket(&door);
        }
        assert_eq!(enter(&old), Err((401, "ticket")));
        assert_eq!(door.entered(), 0);
        assert!(!door.is_open());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_other_end_has_an_owner() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:B9FD 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1 1 0 100 0 0 10 0
   1: 0100007F:B9FD 0100007F:C001 01 00000000:00000000 00:00000000 00000000  1000        0 2 1 0 20 4 30 10 -1
   2: 0100007F:C001 0100007F:B9FD 01 00000000:00000000 00:00000000 00000000  1007        0 3 1 0 20 4 30 10 -1
   3: 0200007F:C002 0100007F:B9FD 01 00000000:00000000 00:00000000 00000000  1000        0 3 1 0 20 4 30 10 -1\n";
        assert_eq!(owner(table, 0xC001, 0xB9FD), Some(1007));
        assert_eq!(owner(table, 0xB9FD, 0xC001), Some(1000));
        assert_eq!(owner(table, 0xC002, 0xB9FD), None, "it does not come from 127.0.0.1");
        assert_eq!(owner(table, 0xC003, 0xB9FD), None);
        let six = "sl local\n   0: 0000000000000000FFFF00000100007F:C001 0000000000000000FFFF00000100007F:B9FD 01 0:0 0:0 0 1001 0 9 1\n";
        assert_eq!(owner(six, 0xC001, 0xB9FD), Some(1001));
        // A real one.
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let client = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        assert!(is_the_user(client.local_addr().unwrap(), port));
        assert!(!is_the_user(([127, 0, 0, 1], 1).into(), port), "nobody is there");
    }
}
