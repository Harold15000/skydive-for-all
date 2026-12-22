//! A WebSocket used concurrently by multiple threads: one reads while another sends, without blocking each other.
//! After the handshake, the socket becomes non-blocking; the reader waits for data with `net::wait` without holding
//! the lock, and the writer holds it only while copying the message to the socket.

use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use tungstenite::client::IntoClientRequest;
use tungstenite::handshake::HandshakeError;
use tungstenite::http::{HeaderName, HeaderValue};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

use super::net::{self, Conn, Url};
use crate::core::clock::{now_ms, sleep_ms};

#[derive(Clone, Debug, PartialEq)]
pub enum WsError {
    /// The server responded to the handshake with this HTTP status (401, 404…).
    Status(u16),
    /// Connection failed or the handshake did not complete in time. A fixed name only, never server text.
    Connect(&'static str),
    /// The connection closed or failed after the handshake.
    Closed,
}

pub struct Ws {
    socket: Mutex<WebSocket<Conn>>,
    /// A clone of the socket, for waiting for data and for closing it from another thread.
    probe: TcpStream,
    closed: AtomicBool,
    heard_at: Mutex<f64>,
}

fn io_name(e: &std::io::Error) -> &'static str {
    if net::is_later(e) { "timeout" } else { "network" }
}

impl Ws {
    /// Connects and handshakes, all within `timeout_ms`. Headers (the key) travel only in the handshake.
    pub fn connect(url: &Url, headers: &[(&str, &str)], timeout_ms: u64) -> Result<Ws, WsError> {
        let started = now_ms();
        let conn = net::connect(url, timeout_ms).map_err(|e| WsError::Connect(io_name(&e)))?;
        let probe = conn.tcp().try_clone().map_err(|e| WsError::Connect(io_name(&e)))?;
        let scheme = if url.tls { "wss" } else { "ws" };
        let mut request = format!("{scheme}://{}{}", url.authority(), url.path)
            .into_client_request()
            .map_err(|_| WsError::Connect("url"))?;
        for (name, value) in headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| WsError::Connect("header"))?;
            let value = HeaderValue::from_str(value).map_err(|_| WsError::Connect("header"))?;
            request.headers_mut().insert(name, value);
        }
        let left = Duration::from_millis((timeout_ms as f64 - (now_ms() - started)).max(1.0) as u64);
        let _ = conn.tcp().set_read_timeout(Some(left));
        let _ = conn.tcp().set_write_timeout(Some(left));
        let config = WebSocketConfig::default().max_message_size(Some(16 << 20)).max_frame_size(Some(16 << 20));
        let (socket, _) = match tungstenite::client::client_with_config(request, conn, Some(config)) {
            Ok(done) => done,
            Err(HandshakeError::Failure(tungstenite::Error::Http(response))) => {
                return Err(WsError::Status(response.status().as_u16()));
            }
            Err(HandshakeError::Failure(tungstenite::Error::Io(e))) => return Err(WsError::Connect(io_name(&e))),
            Err(HandshakeError::Failure(tungstenite::Error::Tls(_))) => return Err(WsError::Connect("tls")),
            Err(HandshakeError::Failure(_)) => return Err(WsError::Connect("handshake")),
            Err(HandshakeError::Interrupted(_)) => return Err(WsError::Connect("timeout")),
        };
        let tcp = socket.get_ref().tcp();
        let ready = tcp.set_read_timeout(None).and(tcp.set_write_timeout(None)).and(tcp.set_nonblocking(true));
        ready.map_err(|e| WsError::Connect(io_name(&e)))?;
        Ok(Ws { socket: Mutex::new(socket), probe, closed: AtomicBool::new(false), heard_at: Mutex::new(now_ms()) })
    }

    fn lock(&self) -> MutexGuard<'_, WebSocket<Conn>> {
        self.socket.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn fail(&self) -> WsError {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.probe.shutdown(Shutdown::Both);
        WsError::Closed
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// When the last data arrived, including a pong.
    pub fn heard_at(&self) -> f64 {
        *self.heard_at.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The next text message, waiting at most `ms` (negative: no cap). None if nothing arrived in time.
    pub fn receive(&self, ms: i32) -> Result<Option<String>, WsError> {
        let deadline = (ms >= 0).then(|| now_ms() + f64::from(ms));
        let mut readable = false;
        loop {
            if self.is_closed() {
                return Err(WsError::Closed);
            }
            let mut progress = false;
            {
                let mut socket = self.lock();
                loop {
                    match socket.read() {
                        Ok(message) => {
                            progress = true;
                            *self.heard_at.lock().unwrap_or_else(|e| e.into_inner()) = now_ms();
                            match message {
                                Message::Text(text) => return Ok(Some(text.as_str().to_string())),
                                Message::Binary(data) => return Ok(Some(String::from_utf8_lossy(&data).into_owned())),
                                Message::Close(_) => {
                                    drop(socket);
                                    return Err(self.fail());
                                }
                                _ => {}
                            }
                        }
                        Err(tungstenite::Error::Io(e)) if net::is_later(&e) => break,
                        Err(_) => {
                            drop(socket);
                            return Err(self.fail());
                        }
                    }
                }
            }
            let left = match deadline {
                Some(at) => {
                    let left = at - now_ms();
                    if left <= 0.0 {
                        return Ok(None);
                    }
                    left.ceil() as i32
                }
                None => 1000,
            };
            // The socket had data but nothing came out (TLS without app data, or a write that goes first): no empty
            // loops.
            if readable && !progress {
                sleep_ms(1.0);
            }
            readable = net::wait(&self.probe, false, left.min(1000)).map_err(|_| self.fail())?;
        }
    }

    pub fn send(&self, text: String) -> Result<(), WsError> {
        self.put(Message::Text(text.into()))
    }

    /// Checks if the connection is still alive; the response only updates `heard_at`.
    pub fn ping(&self) -> Result<(), WsError> {
        self.put(Message::Ping(Vec::new().into()))
    }

    fn put(&self, message: Message) -> Result<(), WsError> {
        if self.is_closed() {
            return Err(WsError::Closed);
        }
        let mut pending = match self.lock().send(message) {
            Ok(()) => false,
            // The message is already in the buffer; it needs to be flushed.
            Err(tungstenite::Error::Io(e)) if net::is_later(&e) => true,
            Err(_) => return Err(self.fail()),
        };
        while pending {
            if self.is_closed() {
                return Err(WsError::Closed);
            }
            net::wait(&self.probe, true, 1000).map_err(|_| self.fail())?;
            pending = match self.lock().flush() {
                Ok(()) => false,
                Err(tungstenite::Error::Io(e)) if net::is_later(&e) => true,
                Err(_) => return Err(self.fail()),
            };
        }
        Ok(())
    }

    /// Closes immediately. The reader receives `Closed`.
    pub fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Ok(mut socket) = self.socket.try_lock() {
            let _ = socket.close(None);
            let _ = socket.flush();
        }
        let _ = self.probe.shutdown(Shutdown::Both);
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        self.close();
    }
}
