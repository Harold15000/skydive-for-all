//! The microphone on Windows: shared WASAPI on the default microphone, with Windows converting to 24 kHz mono PCM16
//! (AUTOCONVERTPCM), which is what transcription expects. While it is open, Windows shows its microphone indicator in
//! the taskbar.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};

use super::ensure_com;
use crate::core::clock::sleep_ms;
use crate::openai::voice::AudioSource;

const RATE: u32 = 24_000;
/// The Windows buffer: 200 ms.
const BUFFER_100NS: i64 = 2_000_000;
const POLL_MS: f64 = 10.0;

type Sink = Box<dyn Fn(Option<Vec<u8>>) + Send + Sync>;

struct Capture {
    client: IAudioClient,
    capture: IAudioCaptureClient,
}

fn open() -> Result<Capture, String> {
    ensure_com();
    let e = |what: &'static str| move |err: windows::core::Error| format!("microphone: {what}: {err}");
    // SAFETY: COM is initialized on this thread; the format lives for the duration of the call.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(e("devices"))?;
        let device = devices.GetDefaultAudioEndpoint(eCapture, eConsole).map_err(e("no default microphone"))?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(e("audio client"))?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER_100NS,
                0,
                &format,
                None,
            )
            .map_err(e("format"))?;
        let capture: IAudioCaptureClient = client.GetService().map_err(e("capture"))?;
        client.Start().map_err(e("start"))?;
        Ok(Capture { client, capture })
    }
}

impl Capture {
    /// Everything Windows has already recorded.
    fn drain(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        // SAFETY: each buffer is read in full while it is ours and returned with ReleaseBuffer.
        unsafe {
            loop {
                let size = self.capture.GetNextPacketSize().map_err(|e| format!("microphone: {e}"))?;
                if size == 0 {
                    break;
                }
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None).map_err(|e| format!("microphone: {e}"))?;
                let bytes = frames as usize * 2;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    out.resize(out.len() + bytes, 0);
                } else {
                    out.extend_from_slice(std::slice::from_raw_parts(data, bytes));
                }
                self.capture.ReleaseBuffer(frames).map_err(|e| format!("microphone: {e}"))?;
            }
        }
        Ok(out)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: for the client that started in `open`.
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

#[derive(Default)]
pub struct WinMic {
    running: Mutex<Option<Arc<AtomicBool>>>,
}

impl AudioSource for WinMic {
    fn start(&self, sink: Sink) -> Result<(), String> {
        self.stop();
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = channel::<Result<(), String>>();
        let flag = stop.clone();
        std::thread::Builder::new()
            .name("microphone".into())
            .spawn(move || {
                let capture = match open() {
                    Ok(c) => {
                        let _ = ready_tx.send(Ok(()));
                        c
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                while !flag.load(Ordering::SeqCst) {
                    sleep_ms(POLL_MS);
                    match capture.drain() {
                        Ok(bytes) if bytes.is_empty() => {}
                        Ok(bytes) => {
                            if !flag.load(Ordering::SeqCst) {
                                sink(Some(bytes));
                            }
                        }
                        Err(_) => {
                            if !flag.load(Ordering::SeqCst) {
                                sink(None);
                            }
                            return;
                        }
                    }
                }
            })
            .map_err(|e| format!("microphone: {e}"))?;
        ready_rx.recv_timeout(Duration::from_secs(3)).map_err(|_| "microphone: it did not start".to_string())??;
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) = Some(stop);
        Ok(())
    }

    fn stop(&self) {
        if let Some(stop) = self.running.lock().unwrap_or_else(|e| e.into_inner()).take() {
            stop.store(true, Ordering::SeqCst);
        }
    }
}
