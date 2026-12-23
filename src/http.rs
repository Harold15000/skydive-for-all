//! The server of the port of the app, only on 127.0.0.1. Any page that the user has open can send something here, so there is
//! a limit for everything that comes in, and what is refused costs nothing: a length is only a number until the bytes are
//! here. One request for each connection, which closes with the answer.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The first line and the headers together. A browser sends here the cookies of every other port of this computer.
const MOST_HEAD: usize = 1024 * 1024;
const MOST_HEADERS: usize = 128;
/// What is read of a body that nobody wanted, and for how long, before closing.
const MOST_LEFT: usize = 1024 * 1024;
const LEFT_TIME: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
struct Limits {
    /// How long a request may take to be here, and an answer to be taken.
    time: Duration,
    /// How many connections are too many: a page can open a lot of them that say nothing.
    many: usize,
    /// How long one of too many may be silent.
    hurry: Duration,
    /// The next ones wait for a place. They must not use up the files that a system lets an app have open, which on a Mac
    /// are 256.
    most: usize,
}

const LIMITS: Limits = Limits { time: Duration::from_secs(10), many: 32, hurry: Duration::from_millis(100), most: 128 };

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Method {
    Get,
    Head,
    Post,
    Put,
    Other,
}

impl Method {
    fn of(name: &str) -> Method {
        match name {
            "GET" => Method::Get,
            "HEAD" => Method::Head,
            "POST" => Method::Post,
            "PUT" => Method::Put,
            _ => Method::Other,
        }
    }

    /// For the log.
    pub fn name(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Head => "HEAD",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Other => "other",
        }
    }
}

/// One of the connections that there are. It stops counting whatever happens.
struct Place {
    all: Arc<AtomicUsize>,
    limits: Limits,
}

impl Place {
    fn take(all: &Arc<AtomicUsize>, limits: Limits) -> Option<Place> {
        let place = Place { all: all.clone(), limits };
        (all.fetch_add(1, Ordering::SeqCst) < limits.most).then_some(place)
    }

    /// With all of them taken there is a hurry, and the ones that say nothing leave soon.
    fn wait_for(all: &Arc<AtomicUsize>, limits: Limits, closed: &AtomicBool) -> Option<Place> {
        let until = Instant::now() + limits.hurry * 10;
        loop {
            let place = Place::take(all, limits);
            if place.is_some() || Instant::now() >= until || closed.load(Ordering::SeqCst) {
                return place;
            }
            std::thread::sleep(limits.hurry / 20);
        }
    }

    fn is_one_of_many(&self) -> bool {
        self.all.load(Ordering::SeqCst) > self.limits.many
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.all.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What comes from the other end, until a given time.
struct Incoming {
    stream: TcpStream,
    place: Place,
    got: Vec<u8>,
    /// Until here, it has been used.
    at: usize,
    until: Instant,
}

impl Incoming {
    /// Waits for more. False if it has ended or it is too late.
    fn more(&mut self) -> bool {
        let (asked, hurry) = (Instant::now(), self.place.limits.hurry);
        loop {
            let until = if self.place.is_one_of_many() { self.until.min(asked + hurry) } else { self.until };
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || self.stream.set_read_timeout(Some(left.min(hurry))).is_err() {
                return false;
            }
            // It only looks, because Windows does not promise anything about what comes when a read gives up.
            match self.stream.peek(&mut [0]) {
                Ok(_) => break,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(_) => return false,
            }
        }
        let mut piece = [0; 16 * 1024];
        let n = self.stream.read(&mut piece).unwrap_or(0);
        self.got.extend_from_slice(&piece[..n]);
        n > 0
    }

    /// The next line, without its end. None if it is longer than `most`, if it does not end or if it is not plain text. The
    /// program of another port can have left a cookie here in any encoding: what is not UTF-8 is only a letter that is lost.
    fn line(&mut self, most: usize) -> Option<String> {
        let mut from = self.at;
        loop {
            if let Some(n) = self.got[from..].windows(2).position(|two| two == b"\r\n") {
                let line = &self.got[self.at..from + n];
                let fits = line.len() <= most;
                let line = String::from_utf8_lossy(line).into_owned();
                self.at = from + n + 2;
                return (fits && !line.contains(|c: char| c.is_ascii_control() && c != '\t')).then_some(line);
            }
            // The end can come in two pieces.
            from = self.got.len().saturating_sub(1).max(self.at);
            if self.got.len() - self.at > most + 1 || !self.more() {
                return None;
            }
        }
    }

    fn take(&mut self, n: usize) -> Option<Vec<u8>> {
        while self.got.len() - self.at < n {
            if !self.more() {
                return None;
            }
        }
        self.at += n;
        Some(self.got[self.at - n..self.at].to_vec())
    }
}

/// How the other end says where its body ends.
enum Body {
    Of(u64),
    InPieces,
}

pub struct Request {
    incoming: Incoming,
    peer: SocketAddr,
    method: Method,
    url: String,
    headers: Vec<(String, String)>,
    body: Body,
}

/// A number with nothing but its digits.
fn number(text: &str, radix: u32) -> Option<u64> {
    let is_plain = !text.is_empty() && text.chars().all(|c| c.is_digit(radix));
    is_plain.then(|| u64::from_str_radix(text, radix).ok())?
}

impl Request {
    /// None if what came is not a request.
    fn read(incoming: &mut Incoming) -> Option<(Method, String, Vec<(String, String)>, Body)> {
        // Whoever wants to talk with TLS waits for an answer, and does not send any line.
        if !incoming.more() || !incoming.got[0].is_ascii_uppercase() {
            return None;
        }
        let first = incoming.line(MOST_HEAD)?;
        let mut words = first.split(' ');
        let (method, url, version) = (words.next()?, words.next()?, words.next()?);
        if words.next().is_some() || !url.starts_with('/') || !url.is_ascii() || !version.starts_with("HTTP/1.") {
            return None;
        }
        let mut headers: Vec<(String, String)> = Vec::new();
        loop {
            let line = incoming.line(MOST_HEAD.checked_sub(incoming.at)?)?;
            if line.is_empty() {
                break;
            }
            let (name, value) = line.split_once(':')?;
            // With a space in the name, two programs can read it in two ways.
            if name.is_empty() || name.contains(char::is_whitespace) || headers.len() == MOST_HEADERS {
                return None;
            }
            headers.push((name.to_string(), value.trim().to_string()));
        }
        let all = |name: &str| headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str()).collect::<Vec<_>>();
        let body = match (all("Content-Length").as_slice(), all("Transfer-Encoding").as_slice()) {
            ([], []) => Body::Of(0),
            // More than what fits in the number is as good as the highest one: nobody is going to read it.
            ([length], []) if !length.is_empty() && length.chars().all(|c| c.is_ascii_digit()) => Body::Of(number(length, 10).unwrap_or(u64::MAX)),
            ([], [how]) if how.eq_ignore_ascii_case("chunked") => Body::InPieces,
            _ => return None,
        };
        Some((Method::of(method), url.to_string(), headers, body))
    }

    pub fn method(&self) -> Method {
        self.method
    }

    /// The path and the query, as they came. It begins with `/`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Every value of a header, in order.
    pub fn headers<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers.iter().filter(move |(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// The other end.
    pub fn peer(&self) -> SocketAddr {
        self.peer
    }

    /// The body. None if it has more than `most` bytes, if it is not all here in time or if it is not UTF-8.
    pub fn text(&mut self, most: usize) -> Option<String> {
        let body = std::mem::replace(&mut self.body, Body::Of(0));
        let fits = |length: u64, most: usize| usize::try_from(length).ok().filter(|n| *n <= most);
        if let Body::Of(length) = body {
            fits(length, most)?;
        }
        // Some wait until they are told to go on.
        if self.headers("Expect").any(|how| how.eq_ignore_ascii_case("100-continue")) {
            self.incoming.stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok()?;
        }
        let bytes = match body {
            Body::Of(length) => self.incoming.take(fits(length, most)?)?,
            Body::InPieces => {
                let mut whole = Vec::new();
                loop {
                    let size = self.incoming.line(64)?;
                    let size = number(size.split(';').next().unwrap_or("").trim(), 16)?;
                    whole.extend(self.incoming.take(fits(size, most - whole.len())?)?);
                    // After each piece, and after the one of nothing that is the last. There can be more headers there, but
                    // nobody sends them.
                    if !self.incoming.line(0)?.is_empty() {
                        return None;
                    }
                    if size == 0 {
                        break whole;
                    }
                }
            }
        };
        String::from_utf8(bytes).ok()
    }

    pub fn answer(mut self, status: u16, headers: &[(&str, &str)], body: &[u8]) {
        let mut out = format!("HTTP/1.1 {status} {}\r\n", reason(status));
        for (name, value) in headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()));
        let mut out = out.into_bytes();
        if self.method != Method::Head {
            out.extend_from_slice(body);
        }
        self.incoming.finish(&out);
    }
}

impl Incoming {
    /// The last thing that is sent. Closing with something unread would make the system throw away the answer, so what comes
    /// is read for a while, and it goes nowhere.
    fn finish(&mut self, answer: &[u8]) {
        if self.stream.write_all(answer).is_err() || self.stream.shutdown(Shutdown::Write).is_err() {
            return;
        }
        self.until = Instant::now() + LEFT_TIME;
        let mut read = 0;
        while read < MOST_LEFT {
            self.got.clear();
            if !self.more() {
                break;
            }
            read += self.got.len();
        }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        415 => "Unsupported Media Type",
        500..600 => "Server Error",
        _ => "Other",
    }
}

pub struct Server {
    port: u16,
    closed: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// Any free port, with 0.
pub fn listen(port: u16) -> std::io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port))
}

impl Server {
    /// Each request goes to `handle` in a thread of its own: one that waits for the end of a task does not stop the others.
    pub fn start(listener: TcpListener, handle: impl Fn(Request) + Send + Sync + 'static) -> std::io::Result<Server> {
        Server::with_limits(listener, LIMITS, handle)
    }

    fn with_limits(listener: TcpListener, limits: Limits, handle: impl Fn(Request) + Send + Sync + 'static) -> std::io::Result<Server> {
        let port = listener.local_addr()?.port();
        let closed = Arc::new(AtomicBool::new(false));
        let done = closed.clone();
        let (handle, all) = (Arc::new(handle), Arc::new(AtomicUsize::new(0)));
        let thread = std::thread::Builder::new().name("control".into()).spawn(move || {
            while !done.load(Ordering::SeqCst) {
                let Ok((stream, peer)) = listener.accept() else {
                    // Without files for one more, it would try again at full speed.
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                let Some(place) = Place::wait_for(&all, limits, &done) else { continue };
                let handle = handle.clone();
                let _ = std::thread::Builder::new().name("control-request".into()).spawn(move || attend(stream, peer, place, &*handle));
            }
        })?;
        Ok(Server { port, closed, thread: Some(thread) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Nobody else comes in. The ones that are being attended end on their own.
    pub fn close(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        self.closed.store(true, Ordering::SeqCst);
        // It is waiting for somebody to come.
        if TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), Duration::from_secs(1)).is_ok() {
            let _ = thread.join();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.close();
    }
}

fn attend(stream: TcpStream, peer: SocketAddr, place: Place, handle: &dyn Fn(Request)) {
    let time = place.limits.time;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(time));
    let mut incoming = Incoming { stream, place, got: Vec::new(), at: 0, until: Instant::now() + time };
    match Request::read(&mut incoming) {
        Some((method, url, headers, body)) => handle(Request { incoming, peer, method, url, headers, body }),
        // A browser opens connections that it may not use.
        None if incoming.got.is_empty() => {}
        None => incoming.finish(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const QUICK: Limits = Limits { time: Duration::from_millis(400), many: 4, hurry: Duration::from_millis(50), most: 8 };

    /// Answers with what it understood.
    fn echo(limits: Limits) -> Server {
        Server::with_limits(listen(0).unwrap(), limits, |mut request| {
            let head = format!("{} {} {:?}", request.method().name(), request.url(), request.headers("x-one").collect::<Vec<_>>());
            // Some are refused without looking at the body.
            if request.url() == "/no" {
                return request.answer(403, &[], b"no");
            }
            let body = request.text(1000);
            request.answer(200, &[("X-Two", "2")], format!("{head} {body:?}").as_bytes());
        })
        .unwrap()
    }

    fn ask(server: &Server, request: &[u8]) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        // It can close before it has taken everything.
        let _ = stream.write_all(request);
        let mut out = Vec::new();
        let _ = stream.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    fn body(server: &Server, request: &str) -> String {
        ask(server, request.as_bytes()).split_once("\r\n\r\n").map(|(_, body)| body.to_string()).unwrap_or_default()
    }

    #[test]
    fn it_understands_what_a_program_sends() {
        let s = echo(LIMITS);
        let whole = ask(&s, b"GET /a?b=c HTTP/1.1\r\nHost: x\r\nX-ONE:  1 \r\nx-one: 2\r\n\r\n");
        assert_eq!(whole, "HTTP/1.1 200 OK\r\nX-Two: 2\r\nContent-Length: 30\r\nConnection: close\r\n\r\nGET /a?b=c [\"1\", \"2\"] Some(\"\")");
        assert_eq!(body(&s, "POST /x HTTP/1.1\r\nContent-Length: 5\r\n\r\nhellothere"), "POST /x [] Some(\"hello\")");
        assert_eq!(body(&s, "PUT /x HTTP/1.0\r\ncontent-length: 0\r\n\r\n"), "PUT /x [] Some(\"\")");
        let pieces = "POST /x HTTP/1.1\r\nTransfer-Encoding: Chunked\r\n\r\n3\r\nabc\r\nA;x=y\r\n0123456789\r\n0\r\n\r\n";
        assert_eq!(body(&s, pieces), "POST /x [] Some(\"abc0123456789\")");
        assert_eq!(ask(&s, b"HEAD /x HTTP/1.1\r\n\r\n").split_once("\r\n\r\n").unwrap().1, "", "the length of what it would be, and nothing more");
        assert!(ask(&s, b"POST /x HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\nab").starts_with("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\n"));
        // The body can come later than the head, and in pieces that end anywhere.
        let mut slow = TcpStream::connect(("127.0.0.1", s.port())).unwrap();
        for piece in ["PO", "ST /x HTTP/1.1\r", "\nContent-Length: 4\r\n\r", "\na", "bcd"] {
            slow.write_all(piece.as_bytes()).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut out = String::new();
        slow.read_to_string(&mut out).unwrap();
        assert!(out.ends_with("POST /x [] Some(\"abcd\")"), "{out}");
        let mut slow = TcpStream::connect(("127.0.0.1", s.port())).unwrap();
        for piece in ["POST /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n2\r", "\nab\r", "\n1\r\nc", "\r\n0\r\n\r", "\n"] {
            slow.write_all(piece.as_bytes()).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut out = String::new();
        slow.read_to_string(&mut out).unwrap();
        assert!(out.ends_with("POST /x [] Some(\"abc\")"), "{out}");
        // Cookies from the program of another port: one that is not UTF-8, and one with a control character of those that
        // are not ASCII.
        for cookie in [&b"caf\xe9"[..], b"\xc2\x85"] {
            let odd = ask(&s, &[b"GET /x HTTP/1.1\r\nCookie: a=", cookie, b"\r\nX-One: 1\r\n\r\n"].concat());
            assert!(odd.ends_with("GET /x [\"1\"] Some(\"\")"), "{odd}");
        }
    }

    /// The library that was here before took as much memory as a request said that it had, and with a huge one the app ended.
    /// Any page could send it.
    #[test]
    fn a_length_is_only_a_number() {
        let s = echo(QUICK);
        for length in ["99999999999999", "18446744073709551615", "99999999999999999999999999"] {
            for path in ["/no", "/x"] {
                let started = Instant::now();
                let answer = ask(&s, format!("POST {path} HTTP/1.1\r\nContent-Length: {length}\r\n\r\nabc").as_bytes());
                assert!(answer.starts_with(if path == "/no" { "HTTP/1.1 403" } else { "HTTP/1.1 200" }) && !answer.contains("abc"), "{answer}");
                assert!(started.elapsed() < Duration::from_secs(4));
            }
        }
        // The answer arrives although nobody read three megabytes.
        let mut big = b"POST /no HTTP/1.1\r\nContent-Length: 900000\r\n\r\n".to_vec();
        big.resize(big.len() + 900_000, b'x');
        assert!(ask(&s, &big).ends_with("\r\n\r\nno"));
        assert_eq!(body(&s, "GET /x HTTP/1.1\r\n\r\n"), "GET /x [] Some(\"\")");
    }

    #[test]
    fn a_body_has_a_limit_and_has_to_be_all_there() {
        let s = echo(QUICK);
        let with = |head: &str, body_: &str| body(&s, &format!("POST /x HTTP/1.1\r\n{head}\r\n\r\n{body_}"));
        assert_eq!(with("Content-Length: 1000", &"a".repeat(1000)), format!("POST /x [] Some({:?})", "a".repeat(1000)));
        assert_eq!(with("Content-Length: 1001", &"a".repeat(1001)), "POST /x [] None");
        assert_eq!(with("Content-Length: 10", "short"), "POST /x [] None");
        assert_eq!(with("Transfer-Encoding: chunked", &format!("3e8\r\n{}\r\n0\r\n\r\n", "a".repeat(1000))), format!("POST /x [] Some({:?})", "a".repeat(1000)));
        for pieces in ["3e9\r\n", "ffffffffffffffff\r\n", "fffffffffffffffffffff\r\n", "-1\r\n", "\r\n", "z\r\n", "3\r\nabcd\r\n0\r\n\r\n", "3\r\nab", "2\r\nab\r\n3e7\r\n", "0\r\n"] {
            assert_eq!(with("Transfer-Encoding: chunked", pieces), "POST /x [] None", "{pieces:?}");
        }
        let odd = ask(&s, b"POST /x HTTP/1.1\r\nContent-Length: 2\r\n\r\n\xff\xfe");
        assert!(odd.ends_with("None"), "{odd}");
    }

    #[test]
    fn what_is_not_a_request_goes_no_further() {
        let s = echo(QUICK);
        let long = "a".repeat(MOST_HEAD);
        for wrong in [
            "GET\r\n\r\n",
            "GET /x\r\n\r\n",
            "GET /x HTTP/2\r\n\r\n",
            "GET  /x HTTP/1.1\r\n\r\n",
            "GET /x y HTTP/1.1\r\n\r\n",
            "GET http://127.0.0.1/x HTTP/1.1\r\n\r\n",
            "OPTIONS * HTTP/1.1\r\n\r\n",
            "GET /x HTTP/1.1\r\nHost\r\n\r\n",
            "GET /x HTTP/1.1\r\nHost : x\r\n\r\n",
            "GET /x HTTP/1.1\r\nHost: x\r\n y\r\n\r\n",
            "GET /x HTTP/1.1\r\n: x\r\n\r\n",
            "GET /x HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            "GET /x HTTP/1.1\r\nContent-Length: +1\r\n\r\n",
            "GET /x HTTP/1.1\r\nContent-Length: 1, 1\r\n\r\n",
            "GET /x HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n",
            "GET /x HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
            "GET /x HTTP/1.1\r\nTransfer-Encoding: gzip\r\n\r\n",
            "GET /x HTTP/1.1\r\nHost: x",
            &format!("GET /{long} HTTP/1.1\r\n\r\n"),
            &format!("GET /x HTTP/1.1\r\nCookie: {long}\r\n\r\n"),
            &format!("GET /x HTTP/1.1\r\n{}\r\n", "a: b\r\n".repeat(MOST_HEADERS + 1)),
        ] {
            let answer = ask(&s, wrong.as_bytes());
            assert!(answer.starts_with("HTTP/1.1 400 Bad Request\r\n") && answer.ends_with("\r\n\r\n"), "{:?}: {answer}", &wrong[..wrong.len().min(80)]);
        }
        for wrong in [b"GET /\xff HTTP/1.1\r\n\r\n".as_slice(), b"GET /x HTTP/1.1\r\nA: b\nHost: y\r\n\r\n", b"GET /x HTTP/1.1\r\nA: \0\r\n\r\n"] {
            assert!(ask(&s, wrong).starts_with("HTTP/1.1 400"), "{wrong:?}");
        }
        // Somebody who wants to talk with TLS, as a browser does with https, does not wait.
        let slow = echo(LIMITS);
        let started = Instant::now();
        assert!(ask(&slow, b"\x16\x03\x01\x02\x00\x01\x00").starts_with("HTTP/1.1 400"));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(ask(&s, b""), "", "nothing for a connection that says nothing");
        // The cookies of the other ports of this computer: as many as a browser keeps.
        let cookies = "c".repeat(180 * 4096);
        assert!(ask(&s, format!("GET /x HTTP/1.1\r\nCookie: {cookies}\r\n\r\n").as_bytes()).starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn the_ones_that_say_nothing_leave_their_place() {
        let s = echo(Limits { time: Duration::from_secs(3), ..QUICK });
        let connect = || TcpStream::connect(("127.0.0.1", s.port())).unwrap();
        // With few there is no hurry.
        let mut slow = connect();
        std::thread::sleep(QUICK.hurry * 4);
        slow.write_all(b"GET /x HT").unwrap();
        std::thread::sleep(QUICK.hurry * 4);
        slow.write_all(b"TP/1.1\r\n\r\n").unwrap();
        let mut out = String::new();
        slow.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200"), "{out}");
        // A crowd that says nothing, or that does not end what it says, does not leave the others without an answer.
        let started = Instant::now();
        let crowd: Vec<TcpStream> = (0..QUICK.most * 3).map(|_| connect()).collect();
        for one in crowd.iter().step_by(2) {
            let _ = (&*one).write_all(b"GET /x HT");
        }
        for _ in 0..QUICK.most {
            assert_eq!(body(&s, "GET /x HTTP/1.1\r\n\r\n"), "GET /x [] Some(\"\")");
        }
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn one_letter_now_and_then_does_not_give_more_time() {
        let s = echo(QUICK);
        let drip = TcpStream::connect(("127.0.0.1", s.port())).unwrap();
        let started = Instant::now();
        while (&drip).write_all(b"G").is_ok() {
            assert!(started.elapsed() < Duration::from_secs(3));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(started.elapsed() >= QUICK.time);
    }

    #[test]
    fn one_that_fails_or_waits_does_not_stop_the_others() {
        let served = Arc::new(Mutex::new(0));
        let count = served.clone();
        let mut s = Server::with_limits(listen(0).unwrap(), QUICK, move |request| {
            match request.url() {
                "/fail" => panic!("on purpose"),
                "/wait" => std::thread::sleep(Duration::from_millis(300)),
                _ => {}
            }
            *count.lock().unwrap() += 1;
            request.answer(200, &[], b"here");
        })
        .unwrap();
        let port = s.port();
        for _ in 0..QUICK.most * 2 {
            assert_eq!(ask(&s, b"GET /fail HTTP/1.1\r\n\r\n"), "");
        }
        std::thread::scope(|threads| {
            let waits = threads.spawn(|| ask(&s, b"GET /wait HTTP/1.1\r\n\r\n"));
            std::thread::sleep(Duration::from_millis(50));
            let started = Instant::now();
            assert!(ask(&s, b"GET / HTTP/1.1\r\n\r\n").ends_with("here"));
            assert!(started.elapsed() < Duration::from_millis(200));
            assert!(waits.join().unwrap().ends_with("here"));
        });
        assert_eq!(*served.lock().unwrap(), 2);
        // Once closed, nobody answers there and somebody else can have it.
        s.close();
        assert!(TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(300)).is_err());
        assert!(listen(port).is_ok());
    }
}
