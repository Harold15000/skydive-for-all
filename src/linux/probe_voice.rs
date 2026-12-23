//! `probe partials WAV [hands_free]`: when each piece of the transcription arrives while a recorded sentence plays, which is
//! what lets a task start before the sentence ends. It uses the voice of the app as it is, with the key and the settings of
//! the data folder, and it spends money. The WAV (16-bit PCM, mono, 24 kHz) plays the part of the microphone.
//!
//! With the key, the press starts with the WAV and is released when it ends. In hands-free mode, the service decides where
//! each sentence ends. The times count from the start of the WAV.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::config::{Config, data_dir};
use crate::core::clock::{now_ms, sleep_ms};
use crate::openai::file_audio::{FileAudio, wav_samples};
use crate::openai::spend::Spend;
use crate::openai::voice::{Callbacks, SpeechTarget, VoiceEvent, VoiceInput, VoiceOptions, connector};

/// What happens, with its time from when the WAV starts playing.
#[derive(Default)]
struct Timeline {
    start: Mutex<f64>,
    lines: Mutex<Vec<(f64, String)>>,
    tickets: AtomicU64,
}

impl Timeline {
    fn begin(&self) {
        *self.start.lock().unwrap_or_else(|e| e.into_inner()) = now_ms();
    }

    /// The absolute time is saved: pre-start events (the connection) come out with negative time.
    fn note(&self, what: impl Into<String>) {
        self.lines.lock().unwrap_or_else(|e| e.into_inner()).push((now_ms(), what.into()));
    }

    fn has_final(&self) -> bool {
        self.lines.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(_, l)| l.starts_with("final") || l.starts_with("stop"))
    }

    fn event(&self, event: VoiceEvent) {
        match event {
            VoiceEvent::Partial(text, _) => self.note(format!("partial: “{text}”")),
            VoiceEvent::SpeechStarted => self.note("the service hears speech"),
            VoiceEvent::Final(..) => {}
            other => self.note(format!("{other:?}")),
        }
    }

    fn render(&self, length: f64) -> String {
        let start = *self.start.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = format!("the WAV lasts {:.2} s\n", length / 1000.0);
        let mut lines = self.lines.lock().unwrap_or_else(|e| e.into_inner()).clone();
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (at, line) in lines {
            out += &format!("{:>6.2} s  {line}\n", (at - start) / 1000.0);
        }
        out.trim_end().to_string()
    }
}

impl SpeechTarget for Timeline {
    fn hold_for_speech(&self) -> Option<u64> {
        self.note("holds: somebody starts to speak");
        Some(self.tickets.fetch_add(1, Ordering::SeqCst) + 1)
    }

    fn submit(&self, text: &str, still_speaking: bool, _ticket: Option<u64>, _speech_end: Option<f64>) -> bool {
        self.note(format!("final{}: “{text}”", if still_speaking { " (still speaking)" } else { "" }));
        true
    }

    fn stop(&self, reason: &str, _ticket: Option<u64>) {
        self.note(format!("stop: {reason}"));
    }

    fn heard_nothing(&self, _ticket: Option<u64>) {
        self.note("no words");
    }

    fn hold_again(&self, ticket: Option<u64>) -> Option<u64> {
        self.note("holds again");
        ticket
    }
}

/// `mode`: None is the key; `hands_free`, the one of the app; `hands_free_live`, hands-free with the live model.
pub fn partials(wav: Option<String>, mode: Option<String>) -> Result<String, String> {
    let hands_free = mode.as_deref().is_some_and(|m| m.starts_with("hands_free"));
    let live = mode.as_deref() == Some("hands_free_live");
    let wav = wav.ok_or("usage: probe partials WAV [hands_free]")?;
    let path = PathBuf::from(&wav);
    let bytes = std::fs::read(&path).map_err(|e| format!("{wav}: {e}"))?;
    // 24 000 samples of 2 bytes per second.
    let length = wav_samples(&bytes)?.len() as f64 / 48.0;
    let data = data_dir()?;
    let config = Config::load(&data)?;
    let key = super::key::load(&data).ok_or("no key: OPENAI_API_KEY, or key.txt in the data folder")?;
    let spend = Arc::new(Spend::open(data.join("spend.jsonl"), config.cap_usd));
    spend.allow().map_err(|e| e.hint)?;
    let timeline = Arc::new(Timeline::default());
    let events = timeline.clone();
    let words = config.words.clone();
    let languages = crate::locale::voice_languages(&config.voice_languages, crate::locale::system_language().as_deref());
    let mut options =
        VoiceOptions { languages, keywords: Arc::new(move || words.clone()), ..VoiceOptions::default() };
    if live {
        options.hands_free_model = options.model.clone();
    }
    let voice = VoiceInput::new(
        timeline.clone(),
        options,
        Arc::new(FileAudio::new(path)),
        connector(key, &config.base_url)?,
        Callbacks { on_status: Arc::new(|_| {}), on_event: Arc::new(move |e| events.event(e)), on_level: Arc::new(|_| {}) },
        Some(spend),
    );
    if hands_free {
        timeline.begin();
        voice.start(true).map_err(|e| e.hint)?;
        timeline.note("hands-free open: the WAV starts");
        sleep_ms(length + 4000.0);
        timeline.note("hands-free closes");
        voice.finish();
    } else {
        // Like between presses: the connection is already ready when pressed.
        voice.keep_ready(|| true);
        sleep_ms(2500.0);
        timeline.begin();
        voice.start(false).map_err(|e| e.hint)?;
        timeline.note("key down: the WAV starts");
        sleep_ms(length);
        timeline.note("key up: the WAV ends");
        voice.finish();
        let end = now_ms() + 8000.0;
        while !timeline.has_final() && now_ms() < end {
            sleep_ms(10.0);
        }
        voice.retire();
    }
    voice.until_over();
    voice.abort();
    Ok(timeline.render(length))
}
