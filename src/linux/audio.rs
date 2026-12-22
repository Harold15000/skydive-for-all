//! The microphone on Linux: `pw-record` (PipeWire) or, if not present, `parecord` (PulseAudio), requesting raw PCM16
//! mono at 24 kHz on standard output, which is what transcription expects. The process lives only while listening.
//!
//! In WSL, PulseAudio routes to the Windows microphone (the WSLg server): that one is never used.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::openai::voice::AudioSource;

/// 20 ms of audio at 24 kHz, 16 bits, mono.
const CHUNK: usize = 960;

type Sink = Box<dyn Fn(Option<Vec<u8>>) + Send + Sync>;

/// The audio server is the WSLg one, which records from the Windows microphone.
fn is_wslg() -> bool {
    std::env::var("PULSE_SERVER").is_ok_and(|s| s.contains("/mnt/wslg"))
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
}

/// The command that records, the first one found.
fn recorder() -> Result<Command, String> {
    if is_wslg() {
        return Err("microphone: the sound of this session is WSLg's (the Windows PC), which is not used".into());
    }
    if on_path("pw-record") {
        let mut c = Command::new("pw-record");
        c.args(["--raw", "--rate", "24000", "--channels", "1", "--format", "s16", "--latency", "20ms", "-"]);
        return Ok(c);
    }
    if on_path("parecord") {
        let mut c = Command::new("parecord");
        c.args(["--raw", "--rate=24000", "--channels=1", "--format=s16le", "--latency-msec=20"]);
        return Ok(c);
    }
    Err("microphone: neither pw-record (PipeWire) nor parecord (PulseAudio) is installed".into())
}

#[derive(Default)]
pub struct LinMic {
    running: Mutex<Option<(Arc<AtomicBool>, Arc<Mutex<Child>>)>>,
}

impl AudioSource for LinMic {
    fn start(&self, sink: Sink) -> Result<(), String> {
        self.stop();
        let mut child = recorder()?
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("microphone: {e}"))?;
        let mut out = child.stdout.take().ok_or("microphone: no output")?;
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(child));
        let (flag, process) = (stop.clone(), child.clone());
        std::thread::Builder::new()
            .name("microphone".into())
            .spawn(move || {
                let mut buf = vec![0u8; CHUNK * 4];
                // A sample chunk split in half is saved for the next one.
                let mut odd: Option<u8> = None;
                loop {
                    match out.read(&mut buf) {
                        Ok(0) | Err(_) => {
                            if !flag.load(Ordering::SeqCst) {
                                sink(None);
                            }
                            break;
                        }
                        Ok(n) => {
                            if flag.load(Ordering::SeqCst) {
                                break;
                            }
                            let mut bytes: Vec<u8> = odd.take().into_iter().collect();
                            bytes.extend_from_slice(&buf[..n]);
                            if bytes.len() % 2 == 1 {
                                odd = bytes.pop();
                            }
                            if !bytes.is_empty() {
                                sink(Some(bytes));
                            }
                        }
                    }
                }
                let mut c = process.lock().unwrap_or_else(|e| e.into_inner());
                let _ = c.kill();
                let _ = c.wait();
            })
            .map_err(|e| format!("microphone: {e}"))?;
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) = Some((stop, child));
        Ok(())
    }

    fn stop(&self) {
        if let Some((stop, child)) = self.running.lock().unwrap_or_else(|e| e.into_inner()).take() {
            stop.store(true, Ordering::SeqCst);
            // When the process dies, reading ends and the thread reaps the child.
            let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wslg_sound_is_refused() {
        // This server runs in WSL: if the audio is from WSLg, it does not record.
        if is_wslg() {
            assert!(recorder().is_err());
        }
    }
}
