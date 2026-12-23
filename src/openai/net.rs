//! Synchronous TCP and TLS connections, no runtime, and each system's «ready to read» wait. Without TLS, only
//! localhost is allowed (for tests with a fake server). Redirects are not followed.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

#[derive(Clone, Debug, PartialEq)]
pub struct Url {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    /// With the query, e.g. `/v1/realtime?intent=transcription`.
    pub path: String,
}

impl Url {
    pub fn parse(text: &str) -> Result<Url, String> {
        let (scheme, rest) = text.trim().split_once("://").ok_or("the URL has no scheme")?;
        let tls = match scheme.to_ascii_lowercase().as_str() {
            "wss" | "https" => true,
            "ws" | "http" => false,
            _ => return Err("the URL has to be https or wss".into()),
        };
        let (authority, path) = match rest.find(['/', '?']) {
            Some(i) if rest[i..].starts_with('/') => (&rest[..i], rest[i..].to_string()),
            Some(i) => (&rest[..i], format!("/{}", &rest[i..])),
            None => (rest, "/".to_string()),
        };
        if authority.contains('@') {
            return Err("the URL cannot carry a user or a password".into());
        }
        let default = if tls { 443 } else { 80 };
        let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
            let (host, after) = inner.split_once(']').ok_or("unclosed IPv6 address")?;
            let port = match after.strip_prefix(':') {
                Some(p) => p.parse().map_err(|_| "invalid port")?,
                None if after.is_empty() => default,
                None => return Err("invalid port".into()),
            };
            (host.to_string(), port)
        } else {
            match authority.rsplit_once(':') {
                Some((host, p)) => (host.to_string(), p.parse().map_err(|_| "invalid port")?),
                None => (authority.to_string(), default),
            }
        };
        if host.is_empty() {
            return Err("the URL has no host".into());
        }
        if !tls && !is_loopback(&host) {
            return Err("without TLS, only localhost is allowed".into());
        }
        Ok(Url { tls, host, port, path })
    }

    /// For the Host header.
    pub fn authority(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if self.port == if self.tls { 443 } else { 80 } { host } else { format!("{host}:{}", self.port) }
    }

    pub fn with_path(&self, path: &str) -> Url {
        Url { path: path.to_string(), ..self.clone() }
    }
}

pub fn is_loopback(host: &str) -> bool {
    let h = host.trim_matches(['[', ']']).to_ascii_lowercase();
    h == "localhost" || h == "::1" || h.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_loopback())
}

pub enum Conn {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Conn {
    pub fn tcp(&self) -> &TcpStream {
        match self {
            Conn::Plain(s) => s,
            Conn::Tls(s) => &s.sock,
        }
    }
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(buf),
            Conn::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(buf),
            Conn::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
        }
    }
}

/// With `ring` (compiles with MinGW without cmake or nasm). rustls marks it obsolete because it lacks post-quantum
/// key exchange; for this app, classic TLS 1.3 is enough.
#[allow(deprecated)]
fn tls_config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let mut config = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .expect("TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            // WebSocket and SSE go over HTTP/1.1.
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            Arc::new(config)
        })
        .clone()
}

/// Why a connection was not opened. It is the same error, known apart: of a request that failed so, nothing went out.
#[derive(Debug)]
struct NotOpened(io::Error);

impl std::fmt::Display for NotOpened {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for NotOpened {}

/// Whether it failed before there was a connection. If not, what was sent may have arrived.
pub fn is_not_opened(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|why| why.is::<NotOpened>())
}

/// Opens the connection with a connect cap. Reads and writes keep that cap until the caller changes it.
pub fn connect(url: &Url, timeout_ms: u64) -> io::Result<Conn> {
    open(url, timeout_ms).map_err(|e| io::Error::new(e.kind(), NotOpened(e)))
}

fn open(url: &Url, timeout_ms: u64) -> io::Result<Conn> {
    let timeout = Duration::from_millis(timeout_ms.max(1));
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no address");
    for addr in (url.host.as_str(), url.port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(tcp) => {
                tcp.set_nodelay(true)?;
                tcp.set_read_timeout(Some(timeout))?;
                tcp.set_write_timeout(Some(timeout))?;
                if !url.tls {
                    return Ok(Conn::Plain(tcp));
                }
                let name = ServerName::try_from(url.host.clone())
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid host name"))?;
                let conn = ClientConnection::new(tls_config(), name).map_err(io::Error::other)?;
                return Ok(Conn::Tls(Box::new(StreamOwned::new(conn, tcp))));
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// An error that only says «nothing right now»: the non-blocking socket, a read cap (Windows returns TimedOut) or a
/// signal.
pub fn is_later(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted)
}

/// Waits until it can read (or write, with `write`) without blocking, at most `ms` (negative: no cap). True if it
/// can; also when the connection closed, so the read discovers it.
#[cfg(unix)]
pub fn wait(tcp: &TcpStream, write: bool, ms: i32) -> io::Result<bool> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let flags = if write { PollFlags::OUT } else { PollFlags::IN };
    let mut fds = [PollFd::new(tcp, flags)];
    let timeout = Timespec { tv_sec: i64::from(ms.max(0) / 1000), tv_nsec: i64::from(ms.max(0) % 1000) * 1_000_000 };
    match poll(&mut fds, (ms >= 0).then_some(&timeout)) {
        Ok(n) => Ok(n > 0),
        Err(rustix::io::Errno::INTR) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[cfg(windows)]
pub fn wait(tcp: &TcpStream, write: bool, ms: i32) -> io::Result<bool> {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{POLLRDNORM, POLLWRNORM, SOCKET, WSAPOLLFD, WSAPoll};
    let mut fd = WSAPOLLFD {
        fd: SOCKET(tcp.as_raw_socket() as usize),
        events: if write { POLLWRNORM } else { POLLRDNORM },
        revents: Default::default(),
    };
    let n = unsafe { WSAPoll(&mut fd, 1, ms) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = Url::parse("wss://api.openai.com/v1/realtime?intent=transcription").unwrap();
        assert_eq!((u.tls, u.host.as_str(), u.port, u.path.as_str()), (true, "api.openai.com", 443, "/v1/realtime?intent=transcription"));
        assert_eq!(u.authority(), "api.openai.com");
        let u = Url::parse("ws://127.0.0.1:8123").unwrap();
        assert_eq!((u.tls, u.port, u.path.as_str()), (false, 8123, "/"));
        assert_eq!(u.authority(), "127.0.0.1:8123");
        assert_eq!(Url::parse("http://[::1]:9/x").unwrap().authority(), "[::1]:9");
        assert!(Url::parse("ws://example.com/").is_err());
        assert!(Url::parse("https://user:pw@example.com/").is_err());
        assert!(Url::parse("ftp://example.com/").is_err());
    }
}
