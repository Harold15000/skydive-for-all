//! An HTTP/1.1 POST whose response is read line by line, for HTTPS (SSE) reservation and warm-up. One connection per
//! request, closed when done. Redirects are not followed.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::net::{self, Conn, Url};
use crate::core::clock::now_ms;

enum Framing {
    Chunked { left: usize, state: Chunk },
    Length(usize),
    Close,
}

#[derive(Clone, Copy, PartialEq)]
enum Chunk {
    Size,
    Data,
    End,
    Done,
}

pub struct Response {
    pub status: u16,
    pub retry_after: Option<String>,
    conn: Conn,
    framing: Framing,
    /// Bytes read from the socket but not yet decoded.
    raw: Vec<u8>,
    /// Decoded body not yet split into lines.
    body: Vec<u8>,
    finished: bool,
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// Sends the request and reads the response header, waiting at most `head_ms` for it.
pub fn post(url: &Url, headers: &[(&str, &str)], body: &[u8], connect_ms: u64, head_ms: u64) -> io::Result<Response> {
    post_unless(&AtomicBool::new(false), url, headers, body, connect_ms, head_ms)
}

/// The same, unless it is cancelled before it goes out: connecting takes its time.
pub fn post_unless(
    cancel: &AtomicBool,
    url: &Url,
    headers: &[(&str, &str)],
    body: &[u8],
    connect_ms: u64,
    head_ms: u64,
) -> io::Result<Response> {
    let mut conn = net::connect(url, connect_ms)?;
    send(cancel, &mut conn, url, headers, body, head_ms)?;
    answer(conn, head_ms)
}

/// The request alone, on a connection that is open.
pub fn send(
    cancel: &AtomicBool,
    conn: &mut Conn,
    url: &Url,
    headers: &[(&str, &str)],
    body: &[u8],
    head_ms: u64,
) -> io::Result<()> {
    let mut head = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Length: {}\r\nConnection: close\r\nUser-Agent: skydive-for-all\r\n",
        url.path,
        url.authority(),
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    if cancel.load(Ordering::SeqCst) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    conn.tcp().set_write_timeout(Some(Duration::from_millis(head_ms.max(1))))?;
    conn.write_all(head.as_bytes())?;
    conn.write_all(body)?;
    conn.flush()
}

/// The header of what comes back, waiting at most `head_ms` for it.
pub fn answer(mut conn: Conn, head_ms: u64) -> io::Result<Response> {
    let until = now_ms() + head_ms as f64;
    let mut raw = Vec::new();
    let mut piece = [0u8; 16 * 1024];
    let end = loop {
        if let Some(i) = find(&raw, b"\r\n\r\n") {
            break i;
        }
        if raw.len() > 64 * 1024 {
            return Err(bad("the header is too long"));
        }
        // In all: one that comes little by little does not get the whole time again with each piece.
        let left = until - now_ms();
        if left <= 0.0 {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer"));
        }
        conn.tcp().set_read_timeout(Some(Duration::from_millis(left.max(1.0) as u64)))?;
        let n = conn.read(&mut piece)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no answer"));
        }
        raw.extend_from_slice(&piece[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
    raw.drain(..end + 4);
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| bad("status"))?;
    let mut framing = Framing::Close;
    let mut retry_after = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let (name, value) = (name.trim().to_ascii_lowercase(), value.trim());
        match name.as_str() {
            "transfer-encoding" if value.to_ascii_lowercase().contains("chunked") => {
                framing = Framing::Chunked { left: 0, state: Chunk::Size };
            }
            "content-length" if !matches!(framing, Framing::Chunked { .. }) => {
                framing = Framing::Length(value.parse().map_err(|_| bad("length"))?);
            }
            "retry-after" => retry_after = Some(value.to_string()),
            _ => {}
        }
    }
    let mut response = Response { status, retry_after, conn, framing, raw, body: Vec::new(), finished: false };
    response.decode();
    Ok(response)
}

impl Response {
    /// Passes raw bytes to the body according to how they are delimited.
    fn decode(&mut self) {
        match &mut self.framing {
            Framing::Close => self.body.append(&mut self.raw),
            Framing::Length(left) => {
                let n = (*left).min(self.raw.len());
                self.body.extend(self.raw.drain(..n));
                *left -= n;
                if *left == 0 {
                    self.finished = true;
                }
            }
            Framing::Chunked { left, state } => loop {
                match *state {
                    Chunk::Size => {
                        let Some(i) = find(&self.raw, b"\r\n") else { return };
                        let line = String::from_utf8_lossy(&self.raw[..i]).into_owned();
                        self.raw.drain(..i + 2);
                        let size = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16).unwrap_or(0);
                        if size == 0 {
                            *state = Chunk::Done;
                            self.finished = true;
                            return;
                        }
                        (*left, *state) = (size, Chunk::Data);
                    }
                    Chunk::Data => {
                        if self.raw.is_empty() {
                            return;
                        }
                        let n = (*left).min(self.raw.len());
                        self.body.extend(self.raw.drain(..n));
                        *left -= n;
                        if *left == 0 {
                            *state = Chunk::End;
                        }
                    }
                    Chunk::End => {
                        if self.raw.len() < 2 {
                            return;
                        }
                        self.raw.drain(..2);
                        *state = Chunk::Size;
                    }
                    Chunk::Done => return,
                }
            },
        }
    }

    /// Reads more from the socket. Checks `cancel` every 50 ms and fails with TimedOut after `idle_ms` without data.
    fn fill(&mut self, cancel: &AtomicBool, idle_ms: f64) -> io::Result<()> {
        let started = now_ms();
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            if now_ms() - started > idle_ms {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "no data"));
            }
            if net::wait(self.conn.tcp(), false, 50)? {
                break;
            }
        }
        self.conn.tcp().set_read_timeout(Some(Duration::from_millis(idle_ms.max(1.0) as u64)))?;
        let mut piece = [0u8; 16 * 1024];
        let n = self.conn.read(&mut piece)?;
        if n == 0 {
            if matches!(self.framing, Framing::Close) {
                self.finished = true;
                return Ok(());
            }
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "cut off"));
        }
        self.raw.extend_from_slice(&piece[..n]);
        self.decode();
        Ok(())
    }

    /// The next line of the body, without the newline. None when done.
    pub fn line(&mut self, cancel: &AtomicBool, idle_ms: f64) -> io::Result<Option<String>> {
        loop {
            if let Some(i) = self.body.iter().position(|&b| b == b'\n') {
                let mut line: Vec<u8> = self.body.drain(..=i).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
            }
            if self.finished {
                if self.body.is_empty() {
                    return Ok(None);
                }
                let rest = std::mem::take(&mut self.body);
                return Ok(Some(String::from_utf8_lossy(&rest).into_owned()));
            }
            self.fill(cancel, idle_ms)?;
        }
    }

    /// The entire body, at most `most` bytes. For error responses, which are only checked for codes.
    pub fn text(&mut self, most: usize, idle_ms: f64) -> String {
        let never = AtomicBool::new(false);
        while !self.finished && self.body.len() < most {
            if self.fill(&never, idle_ms).is_err() {
                break;
            }
        }
        self.body.truncate(most);
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The entire body, or None if it is over `most` bytes or not there after `ms` in all.
    pub fn whole(&mut self, most: usize, ms: f64) -> Option<String> {
        let (never, until) = (AtomicBool::new(false), now_ms() + ms);
        while !self.finished {
            let left = until - now_ms();
            if left <= 0.0 || self.body.len() > most || self.fill(&never, left).is_err() {
                return None;
            }
        }
        Some(String::from_utf8_lossy(&self.body).into_owned())
    }
}
