//! A test microphone: a WAV (16-bit PCM, mono, 24 kHz, the transcription format) that plays from the start, at its
//! real rate, in 20 ms chunks, every time it opens, then stays silent until it closes. Used to test voice end-to-end
//! with synthetic phrases, no microphone or speaker required.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::voice::AudioSource;
use crate::core::clock::{now_ms, sleep_ms};

const RATE: u32 = 24_000;
/// What each delivery carries, like a microphone.
const CHUNK_MS: f64 = 20.0;

/// Samples of a 16-bit PCM WAV, mono, 24 kHz. A data block longer than the file is read to the end.
pub fn wav_samples(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a WAV".into());
    }
    let mut at = 12;
    let mut format_ok = false;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]) as usize;
        let body = at + 8;
        let end = body.saturating_add(size).min(bytes.len());
        match id {
            b"fmt " => {
                let f = bytes.get(body..body + 16).ok_or("incomplete format")?;
                let tag = u16::from_le_bytes([f[0], f[1]]);
                let channels = u16::from_le_bytes([f[2], f[3]]);
                let rate = u32::from_le_bytes([f[4], f[5], f[6], f[7]]);
                let bits = u16::from_le_bytes([f[14], f[15]]);
                if (tag, channels, rate, bits) != (1, 1, RATE, 16) {
                    return Err(format!(
                        "it has to be 16-bit PCM, mono, 24 kHz; this one is of type {tag}, {channels} channels, {rate} Hz, {bits} bits"
                    ));
                }
                format_ok = true;
            }
            b"data" => {
                if !format_ok {
                    return Err("the data comes before the format".into());
                }
                let mut data = bytes[body..end].to_vec();
                data.truncate(data.len() / 2 * 2);
                return Ok(data);
            }
            _ => {}
        }
        // Blocks are aligned to 2 bytes.
        at = body.saturating_add(size).saturating_add(size & 1);
    }
    Err("the WAV has no data".into())
}

pub struct FileAudio {
    path: PathBuf,
    running: Mutex<Option<Arc<AtomicBool>>>,
}

impl FileAudio {
    pub fn new(path: PathBuf) -> FileAudio {
        FileAudio { path, running: Mutex::new(None) }
    }
}

impl AudioSource for FileAudio {
    /// Reads the file on every open, so the phrase can change between tests without a restart.
    fn start(&self, sink: Box<dyn Fn(Option<Vec<u8>>) + Send + Sync>) -> Result<(), String> {
        self.stop();
        let bytes = std::fs::read(&self.path).map_err(|e| format!("test voice: {}: {e}", self.path.display()))?;
        let samples = wav_samples(&bytes).map_err(|e| format!("test voice: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) = Some(stop.clone());
        std::thread::Builder::new()
            .name("test-voice".into())
            .spawn(move || {
                let chunk = (f64::from(RATE) * CHUNK_MS / 1000.0) as usize * 2;
                let began = now_ms();
                let mut at = 0;
                let mut sent = 0u32;
                while !stop.load(Ordering::SeqCst) {
                    let mut piece = samples.get(at..(at + chunk).min(samples.len())).unwrap_or(&[]).to_vec();
                    at += piece.len();
                    piece.resize(chunk, 0);
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    sink(Some(piece));
                    sent += 1;
                    let wait = began + f64::from(sent) * CHUNK_MS - now_ms();
                    if wait > 0.0 {
                        sleep_ms(wait);
                    }
                }
            })
            .map_err(|e| format!("test voice: {e}"))?;
        Ok(())
    }

    fn stop(&self) {
        if let Some(flag) = self.running.lock().unwrap_or_else(|e| e.into_inner()).take() {
            flag.store(true, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = b"RIFF".to_vec();
        out.extend(((36 + data.len()) as u32).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(channels.to_le_bytes());
        out.extend(rate.to_le_bytes());
        out.extend((rate * 2 * u32::from(channels)).to_le_bytes());
        out.extend((2 * channels).to_le_bytes());
        out.extend(16u16.to_le_bytes());
        // A block that is neither format nor data, with an odd size: skipped with its padding.
        out.extend(b"LIST");
        out.extend(3u32.to_le_bytes());
        out.extend([1, 2, 3, 0]);
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    #[test]
    fn reads_only_the_transcription_format() {
        assert_eq!(wav_samples(&wav(24_000, 1, &[1, -2, 3])).unwrap(), vec![1, 0, 254, 255, 3, 0]);
        assert!(wav_samples(&wav(16_000, 1, &[1])).unwrap_err().contains("16000 Hz"));
        assert!(wav_samples(&wav(24_000, 2, &[1, 1])).unwrap_err().contains("2 channels"));
        assert!(wav_samples(b"not a wav file").is_err());
    }

    #[test]
    fn plays_the_file_in_real_time_then_silence() {
        let dir = std::env::temp_dir().join(format!("skydive-voice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sentence.wav");
        // 50 ms of audio: two and a half 20 ms chunks.
        std::fs::write(&path, wav(24_000, 1, &vec![7i16; 1200])).unwrap();
        let audio = FileAudio::new(path.clone());
        let got: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(vec![]));
        let sink = got.clone();
        let began = now_ms();
        audio.start(Box::new(move |c| sink.lock().unwrap().push(c.unwrap()))).unwrap();
        while got.lock().unwrap().len() < 5 {
            assert!(now_ms() < began + 10_000.0, "it does not play");
            sleep_ms(5.0);
        }
        audio.stop();
        sleep_ms(40.0);
        let took = now_ms() - began;
        let chunks = got.lock().unwrap().clone();
        // At its rate, not all at once: each one when its turn comes.
        assert!(chunks.len() as f64 <= took / CHUNK_MS + 1.0, "{} chunks in {took} ms", chunks.len());
        assert!(chunks.iter().all(|c| c.len() == 960));
        assert!(chunks[0].iter().step_by(2).all(|b| *b == 7));
        // The third: 10 ms of audio (480 bytes) and the rest silence.
        assert!(chunks[2][..480].iter().step_by(2).all(|b| *b == 7));
        assert!(chunks[2][480..].iter().all(|b| *b == 0));
        assert!(chunks[3].iter().all(|b| *b == 0));
        // Closed, nothing more arrives.
        let after = got.lock().unwrap().len();
        sleep_ms(60.0);
        assert_eq!(got.lock().unwrap().len(), after);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
