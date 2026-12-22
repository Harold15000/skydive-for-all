//! One JSON object per line, with the same events and fields as OVC's `LiveRunLog`, so `logs_ovc.py` measures Mac and
//! PC the same way. Only numbers, flags, and fixed names: never keys, audio, pixels, written text (only its length),
//! model responses, or paths.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Map, Value};

use super::clock::now_ms;

#[derive(Clone)]
enum Sink {
    None,
    /// The file, its path, and the notice to the thread that flushes it to disk.
    File(Arc<Mutex<File>>, PathBuf, mpsc::Sender<()>),
    Memory(Arc<Mutex<Vec<Value>>>),
}

/// How long the flush thread waits for more lines before flushing.
const FLUSH_EVERY: Duration = Duration::from_millis(200);

/// Each line is written immediately; this thread also flushes it to disk, outside the writing thread. On Windows, the
/// folder does not show the new size of an open file until it is flushed or closed: the day's log appeared as 0 bytes
/// with the app open (measured: `Get-ChildItem` returns 0 after writing, and the real size after `FlushFileBuffers`).
fn flusher(file: Option<File>) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    if let Some(file) = file {
        let _ = std::thread::Builder::new().name("log".into()).spawn(move || {
            while rx.recv().is_ok() {
                std::thread::sleep(FLUSH_EVERY);
                while rx.try_recv().is_ok() {}
                let _ = file.sync_data();
            }
        });
    }
    tx
}

#[derive(Clone)]
pub struct Log {
    sink: Sink,
    scope: Map<String, Value>,
}

/// Current UTC date and time as «20261220-153012».
pub fn stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // From days since 1970 to civil date (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

impl Log {
    pub fn none() -> Log {
        Log { sink: Sink::None, scope: Map::new() }
    }

    pub fn memory() -> (Log, Arc<Mutex<Vec<Value>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        (Log { sink: Sink::Memory(lines.clone()), scope: Map::new() }, lines)
    }

    /// A new file in `folder`: `AAAAMMDD-HHMMSS-live-PID.jsonl`. Two sessions in the same second do not overwrite
    /// each other.
    pub fn open(folder: &Path) -> std::io::Result<Log> {
        std::fs::create_dir_all(folder)?;
        let base = format!("{}-live-{}", stamp(), std::process::id());
        for n in 1..10 {
            let name = if n == 1 { format!("{base}.jsonl") } else { format!("{base}-{n}.jsonl") };
            let path = folder.join(name);
            if let Ok(file) = OpenOptions::new().write(true).create_new(true).open(&path) {
                let flush = flusher(file.try_clone().ok());
                return Ok(Log { sink: Sink::File(Arc::new(Mutex::new(file)), path, flush), scope: Map::new() });
            }
        }
        Err(std::io::Error::other("cannot write log"))
    }

    pub fn path(&self) -> Option<&Path> {
        match &self.sink {
            Sink::File(_, path, _) => Some(path),
            _ => None,
        }
    }

    /// The same file, with `fields` in each line.
    pub fn scoped(&self, fields: Value) -> Log {
        let mut scope = self.scope.clone();
        if let Value::Object(map) = fields {
            scope.extend(map);
        }
        Log { sink: self.sink.clone(), scope }
    }

    pub fn is_on(&self) -> bool {
        !matches!(self.sink, Sink::None)
    }

    pub fn write(&self, event: &str, fields: Value) {
        self.write_at(event, now_ms(), fields);
    }

    pub fn write_at(&self, event: &str, at: f64, fields: Value) {
        if matches!(self.sink, Sink::None) {
            return;
        }
        let mut record = self.scope.clone();
        if let Value::Object(map) = fields {
            for (k, v) in map {
                if !v.is_null() {
                    record.insert(k, v);
                }
            }
        }
        record.insert("event".into(), Value::from(event));
        record.insert("t_ms".into(), Value::from((at * 10.0).round() / 10.0));
        record.insert("brain".into(), Value::from("live"));
        let value = Value::Object(record);
        match &self.sink {
            Sink::None => {}
            Sink::Memory(lines) => lines.lock().unwrap_or_else(|e| e.into_inner()).push(value),
            Sink::File(file, _, flush) => {
                let mut line = value.to_string();
                line.push('\n');
                let _ = file.lock().unwrap_or_else(|e| e.into_inner()).write_all(line.as_bytes());
                let _ = flush.send(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scoped_lines_carry_their_task() {
        let (log, lines) = Log::memory();
        let task = log.scoped(json!({"task": 3}));
        task.write("task_started", json!({"sent_ms": 12.0, "skip": null}));
        let lines = lines.lock().unwrap();
        assert_eq!(lines[0]["task"], 3);
        assert_eq!(lines[0]["event"], "task_started");
        assert!(lines[0].get("skip").is_none());
        assert_eq!(stamp().len(), 15);
    }

    #[test]
    fn each_line_is_in_the_file_while_it_is_open() {
        let folder = std::env::temp_dir().join(format!("skydive-log-{}", std::process::id()));
        let log = Log::open(&folder).unwrap();
        let path = log.path().unwrap().to_path_buf();
        // The size, as shown by the folder: on Windows, the directory entry size (what `Get-ChildItem` and Explorer
        // read), which stayed at 0 with the app open if not flushed. `fs::metadata` does not work for this: it opens
        // the file and always returns the true size. Check before opening the file to read it, because closing
        // another handle can also update it.
        let name = path.file_name().unwrap().to_owned();
        let listed = || {
            std::fs::read_dir(&folder)
                .unwrap()
                .flatten()
                .find(|e| e.file_name() == name)
                .and_then(|e| e.metadata().ok())
                .map_or(0, |m| m.len() as usize)
        };
        log.write("session_started", json!({}));
        log.write("task_started", json!({}));
        // The flush happens without anyone closing the file.
        let deadline = std::time::Instant::now() + FLUSH_EVERY * 10;
        while listed() == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(FLUSH_EVERY / 4);
        }
        let shown = listed();
        let read = std::fs::read_to_string(&path).unwrap();
        assert_eq!(shown, read.len());
        // And each line is written completely, immediately.
        assert_eq!(read.lines().count(), 2);
        assert!(read.contains("\"session_started\""));
        log.write("answer", json!({}));
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 3);
        drop(log);
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&folder).unwrap();
    }
}
