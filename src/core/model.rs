//! What the brain needs from the model: a request, the response line by line, and the chain for the next one. The
//! body is from `LiveAPI.body` and `LiveRequest.message` in OVC (MIT, commit f343f64).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::conversation::Told;
use super::ledger::EarlierScreen;
use super::screen::{Detail, Frame};

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub role: &'static str,
    pub content: String,
    /// Where each block ends that later requests start with too, in bytes. Empty: nothing of it is marked for the cache.
    pub blocks: Vec<usize>,
}

impl Message {
    pub fn user(text: impl Into<String>) -> Message {
        Message { role: "user", content: text.into(), blocks: vec![] }
    }

    /// What was asked before: the part that the next tasks start with too, and all of it, for the rest of this one.
    pub fn told(told: Told) -> Message {
        let blocks = vec![told.stable, told.text.len()];
        Message { role: "user", content: told.text, blocks }
    }

    pub fn assistant(text: impl Into<String>) -> Message {
        Message { role: "assistant", content: text.into(), blocks: vec![] }
    }

    fn body(&self) -> Value {
        if self.blocks.is_empty() {
            return json!(self.content);
        }
        let mut from = 0;
        let mut parts = vec![];
        for &end in self.blocks.iter().filter(|&&end| end > 0) {
            parts.push(json!({
                "type": "input_text", "text": &self.content[from..end], "prompt_cache_breakpoint": {"mode": "explicit"},
            }));
            from = end;
        }
        json!(parts)
    }
}

/// A response that finished successfully, and where the story continues after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    pub response_id: String,
    pub lane: String,
    pub link: u64,
    /// Images the server stores for this chain.
    pub pictures: usize,
    pub from: usize,
    /// Lines of the response, to compare with what was executed.
    pub lines: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelOptions {
    pub model: String,
    pub effort: String,
    /// None if the server does not accept the service level for this model.
    pub tier: Option<String>,
    /// The user's own context, for the message after the instructions. None: that message does not exist.
    pub context: Option<Arc<String>>,
}

impl Default for ModelOptions {
    fn default() -> Self {
        ModelOptions { model: "gpt-6.1-terra".into(), effort: "low".into(), tier: Some("fast".into()), context: None }
    }
}

/// The efforts the model accepts, from least to most.
pub fn efforts(model: &str) -> &'static [&'static str] {
    match model {
        "gpt-6.2-sol" | "gpt-6.3-astra" => &["low", "medium", "high", "xhigh", "max"],
        _ => &["none", "low", "medium", "high", "xhigh", "max"],
    }
}

pub struct Request {
    pub options: ModelOptions,
    pub instructions: Arc<String>,
    pub history: Vec<Message>,
    pub frame: Arc<Frame>,
    /// The response from which this request continues, when nothing happened that the model does not know.
    pub chain: Option<Chain>,
    /// What is in front and has the keyboard, in fixed technical names.
    pub focus: String,
    pub detail: Option<Detail>,
    /// The task notes. A chained request leaves them out: the server already has them.
    pub notes: Option<String>,
    pub earlier: Vec<EarlierScreen>,
    /// The WebSocket already failed in this task: the rest goes over HTTPS.
    pub http_only: bool,
    /// Write to the cache until the end of the request (implicit mode), which works if the next one follows this
    /// chain. Not in a warm-up or the final check, which are not continued: there only the fixed block.
    pub cache_tail: bool,
}

impl Request {
    /// The images this request adds to what the server stores.
    pub fn pictures(&self, chained: bool) -> usize {
        1 + usize::from(self.detail.is_some()) + if chained { 0 } else { self.earlier.len() }
    }

    /// The request body. With `chain` it carries only the new part since that response (and nothing of previous notes
    /// or screens). `stream` goes only over HTTPS.
    pub fn body(&self, chain: Option<&Chain>, stream: bool) -> Value {
        let frame = &self.frame;
        let mut content = vec![
            json!({"type": "input_text", "text": format!("Current screen, {} x {} pixels:{}", frame.width(), frame.height(), self.focus)}),
            json!({"type": "input_image", "image_url": frame.data_url(), "detail": "high"}),
        ];
        if let Some(detail) = &self.detail {
            let r = detail.region;
            content.push(json!({"type": "input_text", "text": format!(
                "The part {} {} {} {} of that screen in full resolution, to read only. Coordinates in commands stay those of the whole screen:",
                r.x as i64, r.y as i64, r.w as i64, r.h as i64)}));
            content.push(json!({"type": "input_image", "image_url": detail.data_url(), "detail": "high"}));
        }
        let mut input: Vec<Value> = Vec::new();
        if chain.is_none() {
            // The fixed instructions (with lessons at the end) go in a developer message with an explicit cache
            // point: with GPT-6.1 Terra, top-level `instructions` are charged without cache in each request. This way
            // they are written once and read at 0.05× (OpenAI cache guide). A chained request does not repeat them:
            // the server already has them in the chain.
            input.push(json!({"role": "developer", "content": [{
                "type": "input_text",
                "text": self.instructions.as_str(),
                "prompt_cache_breakpoint": {"mode": "explicit"},
            }]}));
            // On its own, so that when it changes the instructions stay in the cache.
            input.extend(self.options.context.iter().map(|text| json!({"role": "developer", "content": [{
                "type": "input_text",
                "text": text.as_str(),
                "prompt_cache_breakpoint": {"mode": "explicit"},
            }]})));
        }
        // Then, what only grows, so almost everything stays in the prompt cache.
        if chain.is_none() {
            if let Some(notes) = &self.notes {
                input.push(json!({"role": "user", "content": notes}));
            }
            if !self.earlier.is_empty() {
                let n = self.earlier.len();
                let parts: Vec<Value> = self
                    .earlier
                    .iter()
                    .enumerate()
                    .flat_map(|(i, s)| {
                        let app = s.app.as_ref().map(|a| format!(", with {a} in front")).unwrap_or_default();
                        [
                            json!({"type": "input_text", "text": format!(
                                "Earlier screen {} of {n}, oldest first{app}. Only to read: it is not the current screen.", i + 1)}),
                            json!({"type": "input_image", "image_url": s.data_url(), "detail": "high"}),
                        ]
                    })
                    .collect();
                input.push(json!({"role": "user", "content": parts}));
            }
        }
        let from = chain.map_or(0, |c| c.from.min(self.history.len()));
        for m in &self.history[from..] {
            input.push(json!({"role": m.role, "content": m.body()}));
        }
        input.push(json!({"role": "user", "content": content}));
        let mut body = json!({
            "model": self.options.model,
            "store": false,
            "input": input,
            "reasoning": {"effort": self.options.effort},
            // Implicit: besides the point after the fixed block, one at the end of the last user message, so in a
            // chain each image is written once and then read from the cache.
            "prompt_cache_options": {"mode": if self.cache_tail { "implicit" } else { "explicit" }},
        });
        if stream {
            body["stream"] = json!(true);
        }
        if let Some(tier) = &self.options.tier {
            body["service_tier"] = json!(tier);
        }
        if let Some(chain) = chain {
            body["previous_response_id"] = json!(chain.response_id);
        }
        body
    }
}

/// What the reader leaves behind when done, shared with the brain.
#[derive(Default)]
pub struct ReplyBox {
    pub chain: Mutex<Option<Chain>>,
    pub fell_back: AtomicBool,
}

impl ReplyBox {
    pub fn chain(&self) -> Option<Chain> {
        self.chain.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn fell_back(&self) -> bool {
        self.fell_back.load(Ordering::SeqCst)
    }
}

/// Why a request failed. Only `code` (a fixed name) goes to the log; never server text.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelError {
    pub code: String,
    /// For the capsule, in Spanish.
    pub hint: String,
}

impl ModelError {
    pub fn new(code: &str, hint: &str) -> ModelError {
        ModelError { code: code.into(), hint: hint.into() }
    }
}

/// What comes from the reader: the first output, each line with its arrival time, and the end.
pub trait ReplySink: Send {
    fn first(&mut self, at: f64);
    fn line(&mut self, text: String, at: f64);
}

pub trait Model: Send + Sync {
    /// Sends the request and delivers the response line by line to `sink`, on the reader thread. Leaves the chain for
    /// the next request in `reply`. Returns when the response ends, fails, or `cancel` is set to true.
    fn respond(
        &self,
        request: &Request,
        log: &super::log::Log,
        cancel: &AtomicBool,
        reply: &ReplyBox,
        sink: &mut dyn ReplySink,
    ) -> Result<(), ModelError>;

    /// Opens the connection before it is needed. No content.
    fn open(&self) {}

    /// Warms up the model with the next task's instructions: leaves the fixed block in the server cache and pays for
    /// the first request's slowness before the user asks for anything. No screen or anything of its own.
    fn prime(&self, _options: &ModelOptions, _instructions: Arc<String>, _log: &super::log::Log) {}

    /// A text-only request on its own connection, outside of tasks: the reflection. Returns the response text; if
    /// `cancel` is set to true, cuts off and returns the `cancelled` error.
    fn reflect(&self, _request: &TextRequest, _log: &super::log::Log, _cancel: &AtomicBool) -> Result<String, ModelError> {
        Err(ModelError::new("unavailable", ""))
    }
}

/// What is sent in a request outside of tasks: no full screen, no chain, and no task instructions. Images are small
/// crops with their caption, and go in low detail.
#[derive(Clone, Debug)]
pub struct TextRequest {
    pub options: ModelOptions,
    pub instructions: String,
    pub input: String,
    pub images: Vec<(String, Vec<u8>)>,
    pub max_output: u32,
}

impl TextRequest {
    pub fn body(&self, stream: bool) -> Value {
        let content = if self.images.is_empty() {
            json!(self.input)
        } else {
            let mut parts = vec![json!({"type": "input_text", "text": self.input})];
            for (caption, jpeg) in &self.images {
                parts.push(json!({"type": "input_text", "text": caption}));
                parts.push(json!({"type": "input_image", "image_url": super::screen::data_url(jpeg), "detail": "low"}));
            }
            json!(parts)
        };
        let mut body = json!({
            "model": self.options.model,
            "instructions": self.instructions,
            "input": [{"role": "user", "content": content}],
            "store": false,
            "max_output_tokens": self.max_output,
            "reasoning": {"effort": self.options.effort},
        });
        if stream {
            body["stream"] = json!(true);
        }
        if let Some(tier) = &self.options.tier {
            body["service_tier"] = json!(tier);
        }
        body
    }
}

/// A simulated model: a script decides what to answer for each request. For tests and for trying the desktop without
/// spending (mode `model = simulado`).
pub struct ScriptedModel {
    pub script: Box<dyn Fn(&Request) -> Vec<String> + Send + Sync>,
    /// How long it takes to give the first output and between lines.
    pub first_ms: f64,
    pub line_ms: f64,
    pub requests: Mutex<Vec<Value>>,
    /// The instructions for each requested warm-up.
    pub primed: Mutex<Vec<Arc<String>>>,
    /// What it replies to each reflection, how long it takes, and what was sent to it. Without a script, there is no
    /// reflection.
    pub reflect_script: Option<ReflectScript>,
    pub reflect_ms: f64,
    pub reflections: Mutex<Vec<TextRequest>>,
    next_id: Mutex<u64>,
}

pub type ReflectScript = Box<dyn Fn(&TextRequest) -> Result<String, ModelError> + Send + Sync>;

impl ScriptedModel {
    pub fn new(script: impl Fn(&Request) -> Vec<String> + Send + Sync + 'static) -> ScriptedModel {
        ScriptedModel {
            script: Box::new(script),
            first_ms: 0.0,
            line_ms: 0.0,
            requests: Mutex::new(vec![]),
            primed: Mutex::new(vec![]),
            reflect_script: None,
            reflect_ms: 0.0,
            reflections: Mutex::new(vec![]),
            next_id: Mutex::new(0),
        }
    }
}

impl Model for ScriptedModel {
    fn respond(
        &self,
        request: &Request,
        _log: &super::log::Log,
        cancel: &AtomicBool,
        reply: &ReplyBox,
        sink: &mut dyn ReplySink,
    ) -> Result<(), ModelError> {
        let body = request.body(request.chain.as_ref(), false);
        self.requests.lock().unwrap().push(body);
        let lines = (self.script)(request);
        // «!fail CODE» acts as a failed request, like «budget_spent» when reaching the spending cap.
        if let Some(code) = lines.first().and_then(|l| l.strip_prefix("!fail ")) {
            return Err(ModelError::new(code, ""));
        }
        super::clock::sleep_ms(self.first_ms);
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        sink.first(super::clock::now_ms());
        for line in &lines {
            if cancel.load(Ordering::SeqCst) {
                return Ok(());
            }
            super::clock::sleep_ms(self.line_ms);
            sink.line(line.clone(), super::clock::now_ms());
        }
        let id = {
            let mut n = self.next_id.lock().unwrap();
            *n += 1;
            *n
        };
        let pictures = request.pictures(request.chain.is_some()) + request.chain.as_ref().map_or(0, |c| c.pictures);
        *reply.chain.lock().unwrap() =
            Some(Chain { response_id: format!("resp_{id}"), lane: "lane-1".into(), link: 1, pictures, from: 0, lines: lines.len() });
        Ok(())
    }

    fn prime(&self, _options: &ModelOptions, instructions: Arc<String>, _log: &super::log::Log) {
        self.primed.lock().unwrap().push(instructions);
    }

    fn reflect(&self, request: &TextRequest, _log: &super::log::Log, cancel: &AtomicBool) -> Result<String, ModelError> {
        self.reflections.lock().unwrap().push(request.clone());
        let Some(script) = &self.reflect_script else { return Err(ModelError::new("unavailable", "")) };
        let until = super::clock::now_ms() + self.reflect_ms;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(ModelError::new("cancelled", ""));
            }
            if super::clock::now_ms() >= until {
                return script(request);
            }
            super::clock::sleep_ms(5.0);
        }
    }
}
