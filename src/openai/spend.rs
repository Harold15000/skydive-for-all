//! What each request costs, written down in `spend.jsonl`, and the limit. Past the limit no more requests go out. Prices are
//! per token, of the fast tier of GPT-6.1 Terra; for other tiers they are an upper bound. The transcription is estimated
//! by seconds of audio when the server gives no tokens.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::reply::{Usage, error};
use crate::core::model::ModelError;

/// GPT-6.1 Terra costs 1 USD/M for input and 5 for output; the fast tier costs double. Cache reads are 0.05× input,
/// and writes are 1.25× (30 minutes) or 2.5× (12 hours).
pub const INPUT: f64 = 2e-6;
pub const CACHED: f64 = 0.1e-6;
pub const WRITTEN: f64 = 2.5e-6;
pub const WRITTEN_LONG: f64 = 5e-6;
pub const OUTPUT: f64 = 10e-6;
/// Transcription: input audio and output text per token, and per second when only duration is known.
pub const AUDIO_INPUT: f64 = 6e-6;
pub const AUDIO_TEXT_INPUT: f64 = 2.5e-6;
pub const AUDIO_OUTPUT: f64 = 10e-6;
pub const AUDIO_SECOND: f64 = 0.0001;

pub fn cost(usage: &Usage) -> f64 {
    let plain = usage.input.saturating_sub(usage.cached + usage.written + usage.written_long);
    plain as f64 * INPUT
        + usage.cached as f64 * CACHED
        + usage.written as f64 * WRITTEN
        + usage.written_long as f64 * WRITTEN_LONG
        + usage.output as f64 * OUTPUT
}

pub struct Spend {
    path: Option<PathBuf>,
    /// In dollars, as the bits of an `f64`: it can change while the app runs. 0 means no cap.
    cap: AtomicU64,
    count: Mutex<Count>,
}

struct Count {
    total: f64,
    /// The file is there and could not be read yet: `total` is only what has been spent since.
    is_partial: bool,
}

/// What `path` says that has been spent. With no file, nothing yet; one that is there and cannot be read is an error.
fn read(path: &Path) -> std::io::Result<f64> {
    let file = match File::open(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(0.0),
        file => file?,
    };
    let mut total = 0.0;
    for line in BufReader::new(file).split(b'\n') {
        // A power loss can leave one half written: it says nothing, and the others count.
        if let Ok(entry) = serde_json::from_slice::<Value>(&line?) {
            total += entry["usd"].as_f64().unwrap_or(0.0);
        }
    }
    Ok(total)
}

/// Whether what comes next starts a line. A power loss can leave the last one half written, and what went on from there would not count.
/// Without knowing it, no: a line with nothing in it says nothing.
fn ends_in_a_line(path: &Path) -> bool {
    let last = || -> std::io::Result<[u8; 1]> {
        let (mut file, mut last) = (File::open(path)?, *b"\n");
        if file.metadata()?.len() > 0 {
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
        }
        Ok(last)
    };
    last().is_ok_and(|last| last == *b"\n")
}

impl Spend {
    /// Reads the amount spent so far in `path`. While it cannot, it tries again each time that somebody asks.
    pub fn open(path: PathBuf, cap: f64) -> Spend {
        let count = Mutex::new(Count { total: 0.0, is_partial: true });
        let spend = Spend { path: Some(path), cap: AtomicU64::new(cap.to_bits()), count };
        // Now, and not when the first request goes out.
        drop(spend.count());
        spend
    }

    pub fn in_memory(cap: f64) -> Spend {
        Spend { path: None, cap: AtomicU64::new(cap.to_bits()), count: Mutex::new(Count { total: 0.0, is_partial: false }) }
    }

    fn count(&self) -> MutexGuard<'_, Count> {
        let mut count = self.count.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(path) = self.path.as_ref().filter(|_| count.is_partial) {
            // What has been spent since is in the file too.
            if let Ok(total) = read(path) {
                *count = Count { total, is_partial: false };
            }
        }
        count
    }

    pub fn total(&self) -> f64 {
        self.count().total
    }

    pub fn cap(&self) -> f64 {
        f64::from_bits(self.cap.load(Ordering::Relaxed))
    }

    /// From the next request on.
    pub fn set_cap(&self, cap: f64) {
        self.cap.store(cap.to_bits(), Ordering::Relaxed);
    }

    /// Whether more can be sent. Without knowing what has been spent there is no saying that the cap has not been reached.
    pub fn allow(&self) -> Result<(), ModelError> {
        self.allow_after(0.0)
    }

    /// The same, with `sent` dollars that are not written down yet.
    pub fn allow_after(&self, sent: f64) -> Result<(), ModelError> {
        let cap = self.cap();
        if cap <= 0.0 {
            return Ok(());
        }
        let count = self.count();
        if count.is_partial {
            return Err(error("spend_unreadable"));
        }
        if count.total + sent >= cap { Err(error("budget_spent")) } else { Ok(()) }
    }

    fn append(&self, mut entry: Value, usd: f64) -> f64 {
        let mut count = self.count();
        count.total += usd;
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        entry["at_ms"] = json!(at);
        entry["usd"] = json!((usd * 1e6).round() / 1e6);
        entry["total_usd"] = json!((count.total * 1e6).round() / 1e6);
        if let Some(path) = &self.path {
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                let start = if ends_in_a_line(path) { "" } else { "\n" };
                // All of it at once: whatever stops the app does not find it half way.
                let _ = file.write_all(format!("{start}{entry}\n").as_bytes());
            }
        }
        count.total
    }

    /// A model response. `kind` is `turn` or `warmup`.
    pub fn add(&self, kind: &str, model: &str, usage: &Usage) -> f64 {
        let mut entry = usage.fields();
        entry["kind"] = json!(kind);
        entry["model"] = json!(model);
        self.append(entry, cost(usage))
    }

    /// A response requested without `service_tier`, at the normal tier, which costs half of the fast tier. This is
    /// the reflection: nobody waits for it, so it does not pay for speed.
    pub fn add_standard(&self, kind: &str, model: &str, usage: &Usage) -> f64 {
        let mut entry = usage.fields();
        entry["kind"] = json!(kind);
        entry["model"] = json!(model);
        entry["tier"] = json!("standard");
        self.append(entry, cost(usage) / 2.0)
    }

    /// A response that did not end and was cut, so it never said what it cost: as much as it was allowed to write, which is the most.
    pub fn add_cut(&self, kind: &str, model: &str, standard: bool, most: usize) -> f64 {
        let mut entry = json!({"kind": kind, "model": model, "output_tokens": most, "estimated": true});
        if standard {
            entry["tier"] = json!("standard");
        }
        self.append(entry, most as f64 * OUTPUT * if standard { 0.5 } else { 1.0 })
    }

    /// A transcribed phrase: by tokens if the server provides them, otherwise by seconds of audio sent.
    pub fn add_audio(&self, model: &str, seconds: f64, usage: Option<&Value>) -> f64 {
        let mut entry = json!({"kind": "transcription", "model": model, "audio_seconds": (seconds * 10.0).round() / 10.0});
        let usd = match usage {
            Some(u) if u["type"] == "tokens" || u.get("input_tokens").is_some() => {
                let details = &u["input_token_details"];
                let audio = details["audio_tokens"].as_u64().unwrap_or_else(|| u["input_tokens"].as_u64().unwrap_or(0));
                let text = details["text_tokens"].as_u64().unwrap_or(0);
                let output = u["output_tokens"].as_u64().unwrap_or(0);
                entry["input_tokens"] = json!(audio + text);
                entry["output_tokens"] = json!(output);
                audio as f64 * AUDIO_INPUT + text as f64 * AUDIO_TEXT_INPUT + output as f64 * AUDIO_OUTPUT
            }
            Some(u) if u["type"] == "duration" => u["seconds"].as_f64().unwrap_or(seconds) * AUDIO_SECOND,
            _ => {
                entry["estimated"] = json!(true);
                seconds * AUDIO_SECOND
            }
        };
        self.append(entry, usd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_stops_at_the_cap() {
        let dir = std::env::temp_dir().join(format!("skydive-spend-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("spend.jsonl");
        let _ = std::fs::remove_file(&path);
        let spend = Spend::open(path.clone(), 0.02);
        assert!(spend.allow().is_ok(), "the first time there is no file yet");
        let usage = Usage { input: 5000, cached: 3600, output: 20, ..Default::default() };
        // 1400 × 2e-6 + 3600 × 0.1e-6 + 20 × 10e-6 = 0.00336
        assert!((spend.add("turn", "gpt-6.1-terra", &usage) - 0.00336).abs() < 1e-9);
        // Writing to the cache costs 1.25× input: 1000 × 2e-6 + 1000 × 2.5e-6 = 0.0045.
        let writing = Usage { input: 2000, written: 1000, ..Default::default() };
        assert!((cost(&writing) - 0.0045).abs() < 1e-9);
        assert!(spend.allow().is_ok());
        for _ in 0..5 {
            spend.add("turn", "gpt-6.1-terra", &usage);
        }
        assert_eq!(spend.allow().unwrap_err().code, "budget_spent");
        // A higher cap counts at once, and so does a lower one.
        spend.set_cap(1.0);
        assert!(spend.allow().is_ok());
        spend.set_cap(0.01);
        assert_eq!((spend.cap(), spend.allow().is_err()), (0.01, true));
        spend.set_cap(0.0);
        assert!(spend.allow().is_ok(), "no cap");
        // Spending carries over to the next session.
        let again = Spend::open(path.clone(), 0.02);
        assert!((again.total() - 6.0 * 0.00336).abs() < 1e-6);
        assert!(again.allow().is_err());
        assert!(Spend::open(path.clone(), 0.0).allow().is_ok());
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    /// Another program has it, or it belongs to someone else. Nobody knows then how much of the limit is left: nothing is asked for,
    /// and it is said, until it can be read.
    #[test]
    fn what_cannot_be_read_does_not_start_from_zero() {
        let dir = std::env::temp_dir().join(format!("skydive-unread-{}", std::process::id()));
        let path = dir.join("spend.jsonl");
        // A folder in its place is there and cannot be read, on any system.
        std::fs::create_dir_all(&path).unwrap();
        let spend = Spend::open(path.clone(), 0.02);
        let refused = spend.allow().unwrap_err();
        assert_eq!(refused.code, "spend_unreadable");
        assert!(refused.hint.contains("spend.jsonl"), "{}", refused.hint);
        assert_ne!(crate::locale::Locale::Es.message(&refused.hint), refused.hint, "in Spanish too");
        // With no limit there is none to keep.
        spend.set_cap(0.0);
        assert!(spend.allow().is_ok());
        spend.set_cap(0.02);
        // It counts as soon as it can be read, with what has been spent since.
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "{\"usd\": 0.015}\n").unwrap();
        assert!((spend.add("turn", "gpt-6.1-terra", &Usage { input: 1000, ..Default::default() }) - 0.017).abs() < 1e-9);
        assert!(spend.allow().is_ok());
        spend.set_cap(0.016);
        assert_eq!(spend.allow().unwrap_err().code, "budget_spent");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Who reads the file can tell what OpenAI said that it cost from the most that it can have cost.
    #[test]
    fn a_reply_that_was_cut_is_written_down_as_an_estimate() {
        let dir = std::env::temp_dir().join(format!("skydive-estimate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("spend.jsonl");
        let _ = std::fs::remove_file(&path);
        let spend = Spend::open(path.clone(), 0.0);
        spend.add_cut("turn", "gpt-6.1-terra", false, 6_000);
        spend.add_cut("reflection", "gpt-6.1-terra", true, 6_000);
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<Value> = text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let said: Vec<_> = lines.iter().map(|line| (&line["estimated"], &line["tier"], &line["usd"])).collect();
        assert_eq!(said, [(&json!(true), &Value::Null, &json!(0.06)), (&json!(true), &json!("standard"), &json!(0.03))]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A power loss leaves the last line half written, with no end of line, and the next one would go on from there.
    #[test]
    fn what_is_spent_after_a_line_was_cut_counts_in_the_next_session() {
        let dir = std::env::temp_dir().join(format!("skydive-power-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("spend.jsonl");
        // A million tokens, two dollars.
        let usage = Usage { input: 1_000_000, ..Default::default() };
        for (left, lines) in [("{\"usd\": 0.01}\n{\"at_ms\": 1, \"usd\": 0.0", 4), ("{\"usd\": 0.01}\n", 3), ("{\"usd\": 0.01}", 3)] {
            std::fs::write(&path, left).unwrap();
            let spend = Spend::open(path.clone(), 5.0);
            assert!((spend.total() - 0.01).abs() < 1e-9);
            spend.add("turn", "gpt-6.1-terra", &usage);
            assert!((spend.add("turn", "gpt-6.1-terra", &usage) - 4.01).abs() < 1e-9);
            let (next, text) = (Spend::open(path.clone(), 5.0).total(), std::fs::read_to_string(&path).unwrap());
            assert!((next - 4.01).abs() < 1e-9, "the next session starts from {next}, with this in the file:\n{text}");
            assert!(text.lines().count() == lines && text.ends_with("}\n"), "{text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_line_that_was_cut_does_not_hide_the_ones_after_it() {
        let dir = std::env::temp_dir().join(format!("skydive-cut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("spend.jsonl");
        std::fs::write(&path, b"{\"usd\": 0.01}\n{\"usd\": 0.\xff\xfe\n{\"usd\": 0.02}\n").unwrap();
        assert!((Spend::open(path, 0.0).total() - 0.03).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
