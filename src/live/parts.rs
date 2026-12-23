//! What every system makes in the same way out of the settings: the model and the voice. It is used when the app starts and
//! each time one of them has to be another.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;

use crate::app::{NoVoice, Shell};
use crate::config::{Config, scripted_model};
use crate::core::log::Log;
use crate::core::model::Model;
use crate::core::talk::TalkKey;
use crate::locale::{system_language, voice_languages};
use crate::openai::client::{NoKey, OpenAi};
use crate::openai::file_audio::FileAudio;
use crate::openai::key::Key;
use crate::openai::spend::Spend;
use crate::openai::voice::{AudioSource, VoiceOptions, connector};
use crate::run::VoiceParts;

use super::{System, Talk};

/// Opens the microphone of the system.
pub type Microphone = Box<dyn Fn() -> Arc<dyn AudioSource> + Send + Sync>;

pub struct Maker {
    pub data: PathBuf,
    pub spend: Arc<Spend>,
    pub log: Log,
    pub microphone: Microphone,
}

/// The languages the transcription expects: the ones of the settings or, without them, the one of the system.
pub fn spoken(config: &Config) -> Vec<String> {
    voice_languages(&config.voice_languages, system_language().as_deref())
}

/// Why there is no voice with this key; None if there is.
pub fn no_voice(config: &Config, key: Option<&Key>) -> Option<NoVoice> {
    match key {
        _ if config.is_simulated() => Some(NoVoice::Simulated),
        None => Some(NoVoice::NoKey),
        Some(_) => None,
    }
}

impl Maker {
    /// How the parts are made while the app runs, with what only each system knows how to do.
    pub fn system(
        self: Arc<Self>,
        shell: &Arc<Shell>,
        talk_key: Box<dyn Fn(Talk) + Send + Sync>,
        is_free: Box<dyn Fn(TalkKey) -> bool + Send + Sync>,
        languages: Box<dyn Fn(Vec<String>) + Send + Sync>,
    ) -> System {
        let (models, voices, shell) = (self.clone(), self, shell.clone());
        System {
            model: Box::new(move |config, key| models.model(config, key)),
            voice: Box::new(move |config, key| voices.voice(config, key, &shell)),
            talk_key,
            is_free,
            languages,
        }
    }

    pub fn model(&self, config: &Config, key: Option<&Key>) -> Result<Arc<dyn Model>, String> {
        Ok(match key {
            _ if config.is_simulated() => scripted_model(&self.data, config),
            None => Arc::new(NoKey),
            Some(key) => OpenAi::new(key.clone(), &config.base_url, &config.model, self.spend.clone(), self.log.clone())?,
        })
    }

    /// Without a key there is no voice: only typing.
    pub fn voice(&self, config: &Config, key: Option<&Key>, shell: &Arc<Shell>) -> Result<Option<VoiceParts>, String> {
        let Some(key) = key.filter(|_| no_voice(config, key).is_none()) else { return Ok(None) };
        // With `test_voice`, a WAV plays the part of the microphone.
        let audio: Arc<dyn AudioSource> = match &config.test_voice {
            Some(path) => {
                let path = self.data.join(path);
                self.log.write("test_voice", json!({"file": path.file_name().map(|n| n.to_string_lossy().into_owned())}));
                shell.set_test_voice(true);
                Arc::new(FileAudio::new(path))
            }
            None => (self.microphone)(),
        };
        // The names of `words` help the transcription; they never go to the log.
        let words = config.words.clone();
        let notify = Arc::downgrade(shell);
        Ok(Some(VoiceParts {
            options: VoiceOptions {
                languages: spoken(config),
                keywords: Arc::new(move || words.clone()),
                ear: config.ear,
                ..VoiceOptions::default()
            },
            audio,
            connect: connector(key.clone(), &config.base_url)?,
            callbacks: crate::app::voice_callbacks(shell),
            spend: Some(self.spend.clone()),
            may_listen: Arc::new(|| true),
            notify: Arc::new(move |e| {
                if let Some(shell) = notify.upgrade() {
                    shell.talk_key(e);
                }
            }),
        }))
    }
}
