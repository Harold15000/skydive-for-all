//! The port of an iPhone over its cable, through `usbmuxd`: the program of the system that already speaks to it on macOS, and that
//! most Linux systems have.
//!
//! What it is told and what it answers is a property list in XML, after a header of four numbers of 32 bits with the lowest byte first:
//! the length of it all, the version (1), the kind of message (8, a property list) and a number that comes back in the answer. When it says
//! that the port is open, the same connection goes on being the one with that port.

use std::io::{self, Error, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};

/// Where it listens, on macOS and on Linux.
const SOCKET: &str = "/var/run/usbmuxd";
/// Another place for it, as the other programs for the iPhone take it: `UNIX:` and its path. So the cable can be in another computer, with
/// `ssh -L` in between.
const ELSEWHERE: &str = "USBMUXD_SOCKET_ADDRESS";
/// It is a program of this computer, and it opens a port of the phone in some milliseconds.
const PATIENCE: Duration = Duration::from_secs(2);
const HEADER: usize = 16;
const VERSION: u32 = 1;
const PROPERTY_LIST: u32 = 8;
/// Each device takes about a kilobyte.
const MOST_ANSWER: usize = 1024 * 1024;
/// How many things one inside another there can be in its answers. The ones that it gives have four.
const DEEPEST: usize = 16;

/// A connection with this port of 127.0.0.1 in the iPhone with this identifier or, without one, in the only one that is plugged in.
pub fn connect(device: Option<&str>, port: u16) -> io::Result<UnixStream> {
    let said = std::env::var(ELSEWHERE).unwrap_or_default();
    connect_through(&socket(&said)?, device, port)
}

fn socket(said: &str) -> io::Result<PathBuf> {
    let odd = || Error::new(ErrorKind::InvalidInput, format!("{ELSEWHERE} has to be UNIX: and the path of a socket"));
    if said.is_empty() { Ok(SOCKET.into()) } else { said.strip_prefix("UNIX:/").map(|path| format!("/{path}").into()).ok_or_else(odd) }
}

fn connect_through(socket: &Path, device: Option<&str>, port: u16) -> io::Result<UnixStream> {
    let (_, list) = ask(socket, "ListDevices", "")?;
    let number = number_of(&list, device)?;
    // The port goes with its highest byte first, as in the network.
    let port = port.to_be();
    let which = format!("<key>DeviceID</key><integer>{number}</integer><key>PortNumber</key><integer>{port}</integer>");
    let (stream, answer) = ask(socket, "Connect", &which)?;
    match answer["Number"].as_u64() {
        Some(0) => Ok(stream),
        Some(2) => Err(Error::new(ErrorKind::NotFound, "it has just been unplugged")),
        Some(3) => Err(ErrorKind::ConnectionRefused.into()),
        other => Err(odd(&format!("it does not open the port: {}", other.map_or("no reason".into(), |n| n.to_string())))),
    }
}

fn odd(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, format!("usbmuxd: {what}"))
}

/// Asks one thing in a connection of its own, as the programs of Apple do. `more`: what goes with it, in XML.
fn ask(socket: &Path, what: &str, more: &str) -> io::Result<(UnixStream, Value)> {
    let nobody = |e: Error| Error::new(e.kind(), "usbmuxd, which is what speaks over the cable, is not running here");
    let mut stream = UnixStream::connect(socket).map_err(nobody)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let program = crate::brand::TECH;
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict><key>MessageType</key><string>{what}</string><key>ClientVersionString</key><string>{program}</string>\
         <key>ProgName</key><string>{program}</string><key>kLibUSBMuxVersion</key><integer>3</integer>{more}</dict></plist>\n"
    );
    let header = [(HEADER + body.len()) as u32, VERSION, PROPERTY_LIST, 1];
    stream.write_all(&[header.map(u32::to_le_bytes).concat(), body.into_bytes()].concat())?;

    let mut header = [0; HEADER];
    stream.read_exact(&mut header)?;
    let length = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let length = length.checked_sub(HEADER).filter(|n| *n <= MOST_ANSWER).ok_or_else(|| odd("its answer has an odd length"))?;
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    let answer = std::str::from_utf8(&body).ok().and_then(read).ok_or_else(|| odd("its answer cannot be read"))?;
    Ok((stream, answer))
}

/// The number that this iPhone has for as long as it is plugged in.
fn number_of(list: &Value, device: Option<&str>) -> io::Result<u64> {
    // Some write them with a hyphen, and some without it.
    let plain = |id: &str| id.replace('-', "").to_lowercase();
    let plugged = |device: &Value| {
        let about = &device["Properties"];
        // It also lists the ones that are only on the same network.
        let is_on_a_cable = about["ConnectionType"] == "USB";
        is_on_a_cable.then_some((device["DeviceID"].as_u64()?, plain(about["SerialNumber"].as_str()?)))
    };
    let all: Vec<(u64, String)> = list["DeviceList"].as_array().into_iter().flatten().filter_map(plugged).collect();
    let missing = |what: &str| Error::new(ErrorKind::NotFound, what);
    if let Some(device) = device.map(plain) {
        let its = all.iter().find(|(_, id)| *id == device);
        return its.map(|(number, _)| *number).ok_or_else(|| missing("that iPhone is not plugged in"));
    }
    match all[..] {
        [] => Err(missing("there is no iPhone plugged in")),
        [(number, _)] => Ok(number),
        _ => Err(Error::new(ErrorKind::InvalidInput, "there are several devices plugged in, and nobody has said which one it is")),
    }
}

/// What a property list says. None if it is not one, or if it has something that `usbmuxd` does not write.
fn read(text: &str) -> Option<Value> {
    let mut list = Xml { rest: text };
    loop {
        let (_, tag) = list.tag()?;
        if !tag.starts_with(['?', '!']) && !tag.starts_with("plist") {
            return list.value(tag, DEEPEST);
        }
    }
}

struct Xml<'a> {
    rest: &'a str,
}

impl<'a> Xml<'a> {
    /// The next tag, with the text that is before it.
    fn tag(&mut self) -> Option<(&'a str, &'a str)> {
        let (before, rest) = self.rest.split_once('<')?;
        let (tag, rest) = rest.split_once('>')?;
        self.rest = rest;
        Some((before, tag))
    }

    /// The text up to the end of this tag.
    fn text(&mut self, tag: &str) -> Option<String> {
        let (text, end) = self.tag()?;
        const NAMED: [(&str, &str); 5] = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&amp;", "&")];
        let is_its_end = end.strip_prefix('/') == Some(tag);
        is_its_end.then(|| NAMED.iter().fold(text.to_string(), |text, (name, letter)| text.replace(name, letter)))
    }

    /// What begins with this tag, which has just been read.
    fn value(&mut self, tag: &str, deepest: usize) -> Option<Value> {
        let deepest = deepest.checked_sub(1)?;
        Some(match tag {
            "dict" => {
                let mut all = Map::new();
                loop {
                    match self.tag()?.1 {
                        "/dict" => break Value::Object(all),
                        "key" => {
                            let (key, (_, tag)) = (self.text("key")?, self.tag()?);
                            all.insert(key, self.value(tag, deepest)?);
                        }
                        _ => return None,
                    }
                }
            }
            "array" => {
                let mut all = Vec::new();
                loop {
                    match self.tag()?.1 {
                        "/array" => break Value::Array(all),
                        tag => all.push(self.value(tag, deepest)?),
                    }
                }
            }
            "integer" => self.text(tag)?.trim().parse::<i64>().map_or(Value::Null, Value::from),
            "string" | "data" | "date" | "real" => Value::String(self.text(tag)?),
            "true/" => Value::Bool(true),
            "false/" => Value::Bool(false),
            "dict/" => Value::Object(Map::new()),
            "array/" => Value::Array(Vec::new()),
            "string/" | "data/" => Value::String(String::new()),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Instant;

    use serde_json::json;

    use super::*;

    const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
        \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n";

    /// A made-up `usbmuxd`: to each thing that it is asked, in its own connection, it gives the next of these answers. After the
    /// last one, it sends back whatever comes. The real one is never asked anything here.
    struct Daemon {
        socket: PathBuf,
        asked: Receiver<Value>,
    }

    impl Daemon {
        fn with(answers: Vec<Vec<u8>>) -> Daemon {
            static MADE: AtomicUsize = AtomicUsize::new(0);
            let name = format!("skydive-usb-{}-{}", std::process::id(), MADE.fetch_add(1, Ordering::SeqCst));
            let socket = std::env::temp_dir().join(name);
            let listener = UnixListener::bind(&socket).unwrap();
            let (tell, asked) = channel();
            std::thread::spawn(move || {
                let mut last = None;
                for answer in answers {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut header = [0; HEADER];
                    stream.read_exact(&mut header).unwrap();
                    let numbers: Vec<u32> = header.as_chunks().0.iter().map(|four| u32::from_le_bytes(*four)).collect();
                    assert_eq!(numbers[1..3], [1, 8]);
                    let mut body = vec![0; numbers[0] as usize - HEADER];
                    stream.read_exact(&mut body).unwrap();
                    tell.send(read(std::str::from_utf8(&body).unwrap()).unwrap()).unwrap();
                    stream.write_all(&answer).unwrap();
                    last = Some(stream);
                }
                let Some(mut stream) = last else { return };
                let mut piece = [0; 64];
                while let Ok(n @ 1..) = stream.read(&mut piece) {
                    stream.write_all(&piece[..n]).unwrap();
                }
            });
            Daemon { socket, asked }
        }

        fn connect(&self, device: Option<&str>) -> io::Result<UnixStream> {
            connect_through(&self.socket, device, 47630)
        }
    }

    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.socket);
        }
    }

    fn message(body: &str) -> Vec<u8> {
        let header = [(HEADER + body.len()) as u32, 1, 8, 1];
        [header.map(u32::to_le_bytes).concat(), body.as_bytes().to_vec()].concat()
    }

    fn list_of(what: &str) -> Vec<u8> {
        message(&format!("{HEAD}<dict>\n{what}</dict>\n</plist>\n"))
    }

    /// As the real one writes them: the number, the identifier and whether it is on the cable.
    fn devices(all: &[(u32, &str, bool)]) -> Vec<u8> {
        let one = |(number, id, is_on_a_cable): &(u32, &str, bool)| {
            let kind = if *is_on_a_cable { "USB" } else { "Network" };
            format!(
                "\t<dict>\n\t\t<key>DeviceID</key>\n\t\t<integer>{number}</integer>\n\
                 \t\t<key>MessageType</key>\n\t\t<string>Attached</string>\n\
                 \t\t<key>Properties</key>\n\t\t<dict>\n\t\t\t<key>ConnectionType</key>\n\t\t\t<string>{kind}</string>\n\
                 \t\t\t<key>SerialNumber</key>\n\t\t\t<string>{id}</string>\n\t\t</dict>\n\t</dict>\n"
            )
        };
        let all: String = all.iter().map(one).collect();
        list_of(&format!("\t<key>DeviceList</key>\n\t<array>\n{all}\t</array>\n"))
    }

    fn result(number: u32) -> Vec<u8> {
        list_of(&format!("\t<key>MessageType</key>\n\t<string>Result</string>\n\t<key>Number</key>\n\t<integer>{number}</integer>\n"))
    }

    const PHONE: &str = "00008150-000A1B2C3D4E401C";
    const TABLET: &str = "00008103-000F9E8D7C6B001E";

    #[test]
    fn a_port_of_the_iphone_is_reached_through_the_cable() {
        let daemon = Daemon::with(vec![devices(&[(7, PHONE, true)]), result(0)]);
        let mut stream = daemon.connect(None).unwrap();
        stream.write_all(b"hello, hand").unwrap();
        let mut back = [0; 11];
        stream.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"hello, hand");
        let (list, connect) = (daemon.asked.recv().unwrap(), daemon.asked.recv().unwrap());
        assert_eq!(list["MessageType"], "ListDevices");
        assert_eq!((&connect["MessageType"], &connect["DeviceID"]), (&json!("Connect"), &json!(7)));
        // 47630 is BA0E, and with its highest byte first a number that is read as 0EBA.
        assert_eq!(connect["PortNumber"], 0x0EBA);
    }

    #[test]
    fn the_iphone_is_the_one_that_was_said_however_it_is_written() {
        let all = [(3, TABLET, true), (4, PHONE, false), (9, PHONE, true)];
        for said in [PHONE.to_string(), PHONE.to_lowercase(), PHONE.replace('-', "")] {
            let daemon = Daemon::with(vec![devices(&all), result(0)]);
            daemon.connect(Some(&said)).unwrap();
            daemon.asked.recv().unwrap();
            assert_eq!(daemon.asked.recv().unwrap()["DeviceID"], 9, "the one of the cable, not the same one over the network");
        }
    }

    #[track_caller]
    fn fails(answers: Vec<Vec<u8>>, device: Option<&str>, kind: ErrorKind, words: &str) {
        let error = Daemon::with(answers).connect(device).unwrap_err();
        assert_eq!(error.kind(), kind, "{error}");
        assert!(error.to_string().contains(words), "{error}");
        assert!(!error.to_string().contains(PHONE), "it does not say which one it is: {error}");
    }

    #[test]
    fn what_is_missing_is_told() {
        use ErrorKind::{ConnectionRefused, InvalidInput, NotFound};
        fails(vec![devices(&[])], None, NotFound, "no iPhone plugged in");
        fails(vec![devices(&[(4, PHONE, false)])], None, NotFound, "no iPhone plugged in");
        fails(vec![devices(&[(3, TABLET, true)])], Some(PHONE), NotFound, "that iPhone is not plugged in");
        fails(vec![devices(&[(3, TABLET, true), (9, PHONE, true)])], None, InvalidInput, "several");
        fails(vec![devices(&[(9, PHONE, true)]), result(3)], None, ConnectionRefused, "refused");
        fails(vec![devices(&[(9, PHONE, true)]), result(2)], None, NotFound, "unplugged");
        let nowhere = std::env::temp_dir().join("skydive-usb-nowhere");
        let error = connect_through(&nowhere, None, 1).unwrap_err();
        assert!(error.kind() == NotFound && error.to_string().contains("not running here"), "{error}");
    }

    #[test]
    fn it_can_be_in_another_place() {
        assert_eq!(socket("").unwrap(), Path::new("/var/run/usbmuxd"));
        assert_eq!(socket("UNIX:/run/user/1000/mac").unwrap(), Path::new("/run/user/1000/mac"));
        for odd in ["UNIX:", "UNIX:mac", "/run/user/1000/mac", "127.0.0.1:27015"] {
            assert_eq!(socket(odd).unwrap_err().kind(), ErrorKind::InvalidInput, "{odd}");
        }
    }

    #[test]
    fn an_odd_answer_is_an_error() {
        use ErrorKind::{BrokenPipe, ConnectionReset, InvalidData, UnexpectedEof};
        let long = [u32::MAX, 1, 8, 1].map(u32::to_le_bytes).concat();
        let short = [3u32, 1, 8, 1].map(u32::to_le_bytes).concat();
        fails(vec![long], None, InvalidData, "odd length");
        fails(vec![short], None, InvalidData, "odd length");
        fails(vec![message("<html>no</html>")], None, InvalidData, "cannot be read");
        fails(vec![devices(&[(9, PHONE, true)]), result(6)], None, InvalidData, "the port: 6");
        // It goes in the middle of its answer.
        let mut cut = devices(&[(9, PHONE, true)]);
        cut.truncate(100);
        let socket = std::env::temp_dir().join(format!("skydive-usb-cut-{}", std::process::id()));
        let listener = UnixListener::bind(&socket).unwrap();
        std::thread::spawn(move || listener.accept().unwrap().0.write_all(&cut).unwrap());
        // It can be gone before it is asked anything.
        let error = connect_through(&socket, None, 1).unwrap_err();
        assert!(matches!(error.kind(), UnexpectedEof | ConnectionReset | BrokenPipe), "{error}");
        std::fs::remove_file(&socket).unwrap();
    }

    #[test]
    fn one_that_says_nothing_is_not_waited_for_for_ever() {
        let daemon = Daemon::with(vec![Vec::new()]);
        let start = Instant::now();
        assert!(daemon.connect(None).is_err());
        assert!(start.elapsed() < PATIENCE * 2, "{:?}", start.elapsed());
    }

    #[test]
    fn a_property_list_is_read_whole_or_not_at_all() {
        let text = format!(
            "{HEAD}<dict><key>a &amp; &lt;b&gt;</key><string>&quot;x&quot;</string><key>n</key><integer> -4 </integer>\
             <key>all</key><array><true/><false/><string/><dict/><array/><data>AAEC</data></array></dict></plist>"
        );
        assert_eq!(read(&text), Some(json!({"a & <b>": "\"x\"", "n": -4, "all": [true, false, "", {}, [], "AAEC"]})));
        let end = text.find("</dict></plist>").unwrap();
        for at in (0..end).filter(|at| text.is_char_boundary(*at)) {
            assert_eq!(read(&text[..at]), None, "with {at} bytes");
        }
        assert_eq!(read(&"<array>".repeat(100_000)), None, "nor does it go down for ever");
    }
}
