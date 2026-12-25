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

impl ModelOptions {
    /// The most tokens that a reply can have, with what the model thinks before it. The longest of a thousand had 144, but one that
    /// did not end went on for four minutes, and each token is paid. A limit that is too high counts against the tokens that an
    /// account can ask for in a minute.
    pub fn most_output(&self) -> usize {
        if matches!(self.effort.as_str(), "none" | "low") { 6_000 } else { 25_000 }
    }
}

/// The efforts the model accepts, from least to most.
pub fn efforts(model: &str) -> &'static [&'static str] {
    match model {
        "gpt-6.2-sol" | "gpt-6.3-astra" => &["low", "medium", "high", "xhigh", "max"],
        _ => &["none", "low", "medium", "high", "xhigh", "max"],
    }
}

/// With several monitors, what a request says about them. With one, nothing is said.
#[derive(Clone, Debug)]
pub struct Scene {
    /// How many there are, where they are and how to go from one to another. The first request of an order says it, and any
    /// other that goes without the chain.
    pub intro: String,
    /// What changed since the last image: «WhatsApp is on screen 3 (right). ».
    pub notice: String,
    /// The number of the screen it works on, which is the one in `Request::frame`.
    pub number: usize,
    /// In the first request of an order, all of them: «Screen 1 (left)» and its image.
    pub all: Vec<(String, Arc<Frame>)>,
}

pub struct Request {
    pub options: ModelOptions,
    pub instructions: Arc<String>,
    pub history: Vec<Message>,
    pub frame: Arc<Frame>,
    pub scene: Option<Scene>,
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
    /// The images this request adds to what the server stores. Those of all the screens go once in each order and count as
    /// one: they are not a reason to end the chain sooner.
    pub fn pictures(&self, chained: bool) -> usize {
        1 + usize::from(self.detail.is_some()) + if chained { 0 } else { self.earlier.len() }
    }

    /// What it shows now, and what it says about it.
    fn screen(&self, is_chained: bool) -> Vec<Value> {
        let text = |text: String| json!({"type": "input_text", "text": text});
        let image = |frame: &Frame| json!({"type": "input_image", "image_url": frame.data_url(), "detail": "high"});
        let (frame, focus) = (&self.frame, &self.focus);
        let size = |frame: &Frame| format!("{} x {} pixels:", frame.width(), frame.height());
        let Some(scene) = &self.scene else {
            return vec![text(format!("Current screen, {}{focus}", size(frame))), image(frame)];
        };
        let Scene { intro, notice, number, all } = scene;
        if all.is_empty() {
            let intro = if is_chained { String::new() } else { format!("{intro} ") };
            return vec![text(format!("{intro}{notice}Current screen {number}, {}{focus}", size(frame))), image(frame)];
        }
        let mut content = vec![text(format!("{notice}{intro}{focus}"))];
        for (name, frame) in all {
            content.extend([text(format!("{name}, {}", size(frame))), image(frame)]);
        }
        content
    }

    /// The request body. With `chain` it carries only the new part since that response (and nothing of previous notes
    /// or screens). `stream` goes only over HTTPS.
    pub fn body(&self, chain: Option<&Chain>, stream: bool) -> Value {
        let mut content = self.screen(chain.is_some());
        if let Some(detail) = &self.detail {
            let r = detail.region;
            let screen = self.scene.as_ref().map_or("that screen".to_string(), |scene| format!("screen {}", scene.number));
            content.push(json!({"type": "input_text", "text": format!(
                "The part {} {} {} {} of {screen} in full resolution, to read only. Coordinates in commands stay those of the whole screen:",
                r.x as i64, r.y as i64, r.w as i64, r.h as i64)}));
            content.push(json!({"type": "input_image", "image_url": detail.data_url(), "detail": "high"}));
        }
        let mut input: Vec<Value> = Vec::new();
        if chain.is_none() {
            // The fixed instructions go in a developer message with an explicit cache point: with GPT-6.1 Terra, top-level
            // `instructions` are charged without cache in each request. This way they are written once and read at 0.05×
            // (OpenAI cache guide). The lessons go behind that point. All that is before it seems to decide which server
            // answers, and some take twice as long as others: with them in there, each lesson was another draw. A chained
            // request does not repeat any of it: the server already has it in the chain.
            let (fixed, lessons) = super::prompt::parts(&self.instructions);
            let mut first = vec![json!({
                "type": "input_text",
                "text": fixed,
                "prompt_cache_breakpoint": {"mode": "explicit"},
            })];
            if !lessons.is_empty() {
                first.push(json!({"type": "input_text", "text": lessons}));
            }
            input.push(json!({"role": "developer", "content": first}));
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
                        // With several monitors, «screen 1» is one of them.
                        let (what, of) = match s.monitor {
                            Some(number) => ("image", format!(", of screen {number}")),
                            None => ("screen", String::new()),
                        };
                        [
                            json!({"type": "input_text", "text": format!(
                                "Earlier {what} {} of {n}, oldest first{of}{app}. Only to read: it is not the current {what}.", i + 1)}),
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
            "max_output_tokens": self.options.most_output(),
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
    /// The request had a chain to go on from and went whole: the model has none of the images from before.
    pub started_over: AtomicBool,
}

impl ReplyBox {
    pub fn chain(&self) -> Option<Chain> {
        self.chain.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn fell_back(&self) -> bool {
        self.fell_back.load(Ordering::SeqCst)
    }

    pub fn starts_over(&self) -> bool {
        self.started_over.load(Ordering::SeqCst)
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
    /// How long a request takes to go out. One that is cancelled meanwhile does not, as with the real client.
    pub send_ms: f64,
    /// How long it takes to give the first output and between lines.
    pub first_ms: f64,
    pub line_ms: f64,
    /// How long the end of a reply takes to arrive after its last line.
    pub tail_ms: f64,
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
            send_ms: 0.0,
            first_ms: 0.0,
            line_ms: 0.0,
            tail_ms: 0.0,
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
        super::clock::sleep_ms(self.send_ms);
        {
            let mut requests = self.requests.lock().unwrap();
            if cancel.load(Ordering::SeqCst) {
                return Ok(());
            }
            requests.push(body);
        }
        let mut lines = (self.script)(request);
        // «!lost» acts as a server that no longer has the response this request goes on from: it goes again, whole.
        if lines.first().is_some_and(|l| l == "!lost") {
            lines.remove(0);
            reply.started_over.store(true, Ordering::SeqCst);
            if let Some(last) = self.requests.lock().unwrap().last_mut() {
                *last = request.body(None, false);
            }
        }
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
        super::clock::sleep_ms(self.tail_ms);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::geometry::Rect;
    use crate::core::screen::Bgra;

    fn image(width: u32, height: u32, x: f64) -> Arc<Frame> {
        let rect = Rect::new(x, 0.0, width as f64, height as f64);
        Arc::new(Frame::from_image(Bgra::filled(width, height, 90, 90, 90), rect, 0.0))
    }

    fn request(scene: Option<Scene>) -> Request {
        Request {
            options: ModelOptions::default(),
            instructions: Arc::new("the fixed block".into()),
            history: vec![Message::user("Instruction: x")],
            frame: image(320, 200, 0.0),
            scene,
            chain: None,
            focus: " In front: notepad.".into(),
            detail: None,
            notes: None,
            earlier: vec![],
            http_only: false,
            cache_tail: true,
        }
    }

    fn chain() -> Chain {
        Chain { response_id: "r1".into(), lane: "lane-1".into(), link: 1, pictures: 3, from: 1, lines: 1 }
    }

    /// Of the last message, the texts, and «image» where there is one.
    fn parts(body: &Value) -> Vec<String> {
        let last = body["input"].as_array().unwrap().last().unwrap();
        let text = |p: &Value| p["text"].as_str().map_or("image".to_string(), str::to_string);
        last["content"].as_array().unwrap().iter().map(text).collect()
    }

    /// All that goes before the first point of the cache decides which server answers. With the lessons in there it was another one
    /// for each user, and each new lesson changed it and threw away what the cache had.
    #[test]
    fn the_lessons_go_behind_the_block_that_everybody_has() {
        use crate::core::{os::Os, prompt};
        for os in [Os::Windows, Os::Linux, Os::Mac] {
            let sent = |lessons: &str| {
                let whole = prompt::with_lessons(os, lessons);
                let asked = Request { instructions: Arc::new(whole.clone()), ..request(None) };
                let content = asked.body(None, false)["input"][0]["content"].as_array().unwrap().clone();
                // The model reads the same words, in the same order.
                assert_eq!(content.iter().map(|part| part["text"].as_str().unwrap()).collect::<String>(), whole);
                content
            };
            let (none, some) = (sent(""), sent("- The bank opens in Edge"));
            let fixed = json!({"type": "input_text", "text": prompt::instructions(os), "prompt_cache_breakpoint": {"mode": "explicit"}});
            assert_eq!((&none[0], &some[0]), (&fixed, &fixed));
            // They are not one more point: a request writes four at most, and they are short.
            assert_eq!((some.len(), some[1].get("prompt_cache_breakpoint")), (2, None));
        }
    }

    #[test]
    fn with_one_screen_nothing_is_said_about_screens() {
        assert_eq!(parts(&request(None).body(None, false)), ["Current screen, 320 x 200 pixels: In front: notepad.", "image"]);
        assert_eq!(request(None).pictures(false), 1);
    }

    #[test]
    fn the_first_request_of_an_order_has_an_image_of_every_screen() {
        let all = vec![("Screen 1 (left)".to_string(), image(160, 100, -160.0)), ("Screen 2 (right)".to_string(), image(320, 200, 0.0))];
        let scene = Scene { intro: "The user has 2 screens.".into(), notice: String::new(), number: 2, all };
        let r = request(Some(scene));
        let body = r.body(None, false);
        assert_eq!(
            parts(&body),
            [
                "The user has 2 screens. In front: notepad.",
                "Screen 1 (left), 160 x 100 pixels:",
                "image",
                "Screen 2 (right), 320 x 200 pixels:",
                "image",
            ]
        );
        let last = body["input"].as_array().unwrap().last().unwrap();
        assert_eq!(last["content"][2]["detail"], "high");
        assert_eq!(last["content"][4]["image_url"], json!(r.frame.data_url()));
        // They go once in each order: they do not make the chain end sooner.
        assert_eq!(r.pictures(false), 1);
    }

    #[test]
    fn the_next_ones_only_have_the_screen_it_works_on() {
        let scene = Scene {
            intro: "The user has 2 screens.".into(),
            notice: "WhatsApp is on screen 1 (left). ".into(),
            number: 1,
            all: vec![],
        };
        let mut r = request(Some(scene));
        r.chain = Some(chain());
        assert_eq!(
            parts(&r.body(r.chain.as_ref(), false)),
            ["WhatsApp is on screen 1 (left). Current screen 1, 320 x 200 pixels: In front: notepad.", "image"]
        );
        // Without the chain, the model does not have what the first one said.
        assert_eq!(
            parts(&r.body(None, false))[0],
            "The user has 2 screens. WhatsApp is on screen 1 (left). Current screen 1, 320 x 200 pixels: In front: notepad."
        );
    }

    #[test]
    fn a_close_up_says_which_screen_it_is_of() {
        let caption = |scene: Option<Scene>| {
            let mut r = request(scene);
            r.detail = Some(Detail { jpeg: vec![], region: Rect::new(10.0, 20.0, 60.0, 40.0), width: 120, height: 80 });
            let mut parts = parts(&r.body(None, false));
            parts.swap_remove(parts.len() - 2)
        };
        let of = |screen: &str| {
            format!("The part 10 20 60 40 of {screen} in full resolution, to read only. Coordinates in commands stay those of the whole screen:")
        };
        assert_eq!(caption(None), of("that screen"));
        // It goes after the images of all of them, and the last one may be another.
        let all = vec![("Screen 1 (left)".to_string(), image(320, 200, 0.0)), ("Screen 2 (right)".to_string(), image(160, 100, 320.0))];
        assert_eq!(caption(Some(Scene { intro: String::new(), notice: String::new(), number: 1, all })), of("screen 1"));
    }

    #[test]
    fn an_earlier_image_says_which_screen_it_was() {
        let mut r = request(None);
        let seen = image(64, 40, 0.0);
        r.earlier = vec![EarlierScreen::new(&seen, Some("Chrome".into()), None)];
        let caption = |r: &Request| r.body(None, false)["input"][1]["content"][0]["text"].clone();
        assert_eq!(caption(&r), "Earlier screen 1 of 1, oldest first, with Chrome in front. Only to read: it is not the current screen.");
        r.earlier = vec![EarlierScreen::new(&seen, Some("Chrome".into()), Some(3))];
        assert_eq!(caption(&r), "Earlier image 1 of 1, oldest first, of screen 3, with Chrome in front. Only to read: it is not the current image.");
    }
}
