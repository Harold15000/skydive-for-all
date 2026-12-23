//! The model behind a switch. The brain and what learns keep this one for as long as the app runs; what is behind it can
//! be another (a new key) or nobody, while the app is on hold: then no request goes out and no connection stays open.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use crate::core::clock::now_ms;
use crate::core::log::Log;
use crate::core::model::{Model, ModelError, ModelOptions, ReplyBox, ReplySink, Request, ScriptedModel, TextRequest};
use crate::openai::client::{NoKey, OpenAi};
use crate::openai::reply;

/// How often something that waits looks whether it is still wanted.
const LOOK_MS: u64 = 50;
/// What an order waits for the model of an app that has just come back from a pause.
const COMING_MS: f64 = 5000.0;

/// What can be behind the switch.
pub trait Behind: Model {
    /// Nobody asks it for anything else: nothing more goes out, and what it has open closes as soon as it has said what it
    /// cost.
    fn leave(&self) {}
}

impl Behind for ScriptedModel {}

impl Behind for NoKey {}

impl Behind for OpenAi {
    fn leave(&self) {
        self.retire();
    }
}

type Place = Option<Arc<dyn Behind>>;

pub struct Switch {
    model: Mutex<Place>,
    changed: Condvar,
}

impl Switch {
    pub fn new(model: Arc<dyn Behind>) -> Arc<Switch> {
        Arc::new(Switch { model: Mutex::new(Some(model)), changed: Condvar::new() })
    }

    /// Another model from the next request on, or nobody.
    pub fn set(&self, model: Place) {
        let old = std::mem::replace(&mut *self.lock(), model);
        self.changed.notify_all();
        // Outside the lock: closing a connection takes its time.
        if let Some(old) = old {
            old.leave();
        }
    }

    fn lock(&self) -> MutexGuard<'_, Place> {
        self.model.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Until there is another model, and at most `LOOK_MS`.
    fn wait<'a>(&self, model: MutexGuard<'a, Place>) -> MutexGuard<'a, Place> {
        self.changed.wait_timeout(model, Duration::from_millis(LOOK_MS)).unwrap_or_else(|e| e.into_inner()).0
    }

    fn now(&self) -> Place {
        self.lock().clone()
    }

    /// The model of now or, with nobody there, the one that comes in the next `ms`. None also if it is cancelled.
    fn coming(&self, cancel: &AtomicBool, ms: f64) -> Place {
        let until = now_ms() + ms;
        let mut model = self.lock();
        while model.is_none() && !cancel.load(Ordering::SeqCst) && now_ms() < until {
            model = self.wait(model);
        }
        model.clone().filter(|_| !cancel.load(Ordering::SeqCst))
    }
}

impl Model for Switch {
    fn respond(
        &self,
        request: &Request,
        log: &Log,
        cancel: &AtomicBool,
        reply: &ReplyBox,
        sink: &mut dyn ReplySink,
    ) -> Result<(), ModelError> {
        match self.coming(cancel, COMING_MS) {
            Some(model) => model.respond(request, log, cancel, reply, sink),
            None if cancel.load(Ordering::SeqCst) => Ok(()),
            None => Err(reply::error("paused")),
        }
    }

    fn open(&self) {
        if let Some(model) = self.now() {
            model.open();
        }
    }

    fn prime(&self, options: &ModelOptions, instructions: Arc<String>, log: &Log) {
        if let Some(model) = self.now() {
            model.prime(options, instructions, log);
        }
    }

    /// What learns can wait: with the app on hold it goes on afterwards, and one that had already gone out is cut.
    fn reflect(&self, request: &TextRequest, log: &Log, cancel: &AtomicBool) -> Result<String, ModelError> {
        let cancelled = || ModelError::new("cancelled", "");
        let model = self.coming(cancel, f64::INFINITY).ok_or_else(cancelled)?;
        let (cut, done) = (AtomicBool::new(false), AtomicBool::new(false));
        std::thread::scope(|threads| {
            threads.spawn(|| {
                let mut now = self.lock();
                while !done.load(Ordering::SeqCst) {
                    if cancel.load(Ordering::SeqCst) || !now.as_ref().is_some_and(|now| Arc::ptr_eq(now, &model)) {
                        return cut.store(true, Ordering::SeqCst);
                    }
                    now = self.wait(now);
                }
            });
            let result = model.reflect(request, log, &cut);
            done.store(true, Ordering::SeqCst);
            // Whatever a connection says when it is cut, it was cut.
            if result.is_err() && cut.load(Ordering::SeqCst) { Err(cancelled()) } else { result }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::clock::sleep_ms;
    use crate::core::model::Message;
    use crate::openai::fake::{Fake, reply_events};
    use crate::openai::spend::Spend;
    use crate::openai::tests::{Collect, client, request};
    use crate::run::tests::until;
    use serde_json::json;

    fn learn(text: &str) -> TextRequest {
        TextRequest { options: ModelOptions::default(), instructions: String::new(), input: text.into(), images: vec![], max_output: 100 }
    }

    fn learner(ms: f64) -> ScriptedModel {
        let mut model = ScriptedModel::new(|_| vec![]);
        model.reflect_script = Some(Box::new(|_| Ok("learned".into())));
        model.reflect_ms = ms;
        model
    }

    #[test]
    fn on_hold_nothing_goes_out_and_what_learns_waits() {
        let model = Arc::new(learner(0.0));
        let switch = Switch::new(model.clone());
        switch.open();
        switch.prime(&ModelOptions::default(), Arc::new("fixed".into()), &Log::none());
        assert_eq!(model.primed.lock().unwrap().len(), 1);

        switch.set(None);
        assert_eq!(Arc::strong_count(&model), 1, "it lets go of the model, and with it of its connection");
        switch.prime(&ModelOptions::default(), Arc::new("fixed".into()), &Log::none());
        assert_eq!(model.primed.lock().unwrap().len(), 1);
        let cancel = AtomicBool::new(true);
        assert_eq!(switch.reflect(&learn("a"), &Log::none(), &cancel).unwrap_err().code, "cancelled");

        // It goes on by itself when the app does.
        let waiting = switch.clone();
        let thread = std::thread::spawn(move || waiting.reflect(&learn("b"), &Log::none(), &AtomicBool::new(false)));
        sleep_ms(60.0);
        assert!(!thread.is_finished() && model.reflections.lock().unwrap().is_empty());
        switch.set(Some(model.clone()));
        assert_eq!(thread.join().unwrap().unwrap(), "learned");
        assert_eq!(model.reflections.lock().unwrap().len(), 1);
    }

    #[test]
    fn what_was_learning_is_cut() {
        let switch = Switch::new(Arc::new(learner(20_000.0)));
        let (learning, began) = (switch.clone(), now_ms());
        let thread = std::thread::spawn(move || learning.reflect(&learn("a"), &Log::none(), &AtomicBool::new(false)));
        sleep_ms(60.0);
        switch.set(None);
        assert_eq!(thread.join().unwrap().unwrap_err().code, "cancelled");
        assert!(now_ms() - began < 10_000.0);
    }

    fn order() -> Request {
        request(vec![Message::user("Instruction: x")], None)
    }

    /// Its answers take one second from the first event to the last one.
    fn slow() -> Fake {
        Fake::start(true, |_| {
            let mut events = vec![json!({"type": "response.created", "response": {"id": "r"}}), json!({"type": "_wait", "ms": 1000})];
            events.extend(reply_events("r", "done"));
            events
        })
    }

    #[test]
    fn an_order_waits_for_the_model_of_an_app_that_has_just_come_back() {
        let done = || Arc::new(ScriptedModel::new(|_| vec!["done".into()]));
        let switch = Switch::new(done());
        switch.set(None);
        let asking = switch.clone();
        let thread = std::thread::spawn(move || {
            let mut sink = Collect::default();
            asking.respond(&order(), &Log::none(), &AtomicBool::new(false), &ReplyBox::default(), &mut sink).map(|()| sink.lines)
        });
        sleep_ms(60.0);
        assert!(!thread.is_finished());
        switch.set(Some(done()));
        assert_eq!(thread.join().unwrap().unwrap(), ["done"]);
        // Once it is stopped, it waits for nobody.
        switch.set(None);
        switch.respond(&order(), &Log::none(), &AtomicBool::new(true), &ReplyBox::default(), &mut Collect::default()).unwrap();
    }

    /// OpenAI charges for the whole answer also when nobody reads it, and only the connection it comes through can tell.
    #[test]
    fn the_connection_closes_when_the_last_answer_has_said_what_it_costs() {
        let (fake, spend) = (slow(), Arc::new(Spend::in_memory(0.0)));
        let switch = Switch::new(client(&fake, spend.clone()));
        let cancel = Arc::new(AtomicBool::new(false));
        let (asking, stop) = (switch.clone(), cancel.clone());
        let thread = std::thread::spawn(move || {
            asking.respond(&order(), &Log::none(), &stop, &ReplyBox::default(), &mut Collect::default())
        });
        assert!(until(|| !fake.seen.socket.lock().unwrap().is_empty()));
        cancel.store(true, Ordering::SeqCst);
        switch.set(None);
        thread.join().unwrap().unwrap();
        assert_eq!((spend.total(), fake.seen.open.load(Ordering::SeqCst)), (0.0, 1));
        assert!(until(|| spend.total() > 0.0), "nobody counts what it cost");
        assert!(until(|| fake.seen.open.load(Ordering::SeqCst) == 0), "it stays open");
    }

    #[test]
    fn a_connection_with_nothing_to_say_closes_at_once() {
        let (fake, spend) = (slow(), Arc::new(Spend::in_memory(0.0)));
        let switch = Switch::new(client(&fake, spend.clone()));
        switch.open();
        assert!(until(|| fake.seen.open.load(Ordering::SeqCst) == 1));
        // Also with a warm-up on its way: it has a connection of its own, and it is counted too.
        switch.prime(&ModelOptions::default(), Arc::new("fixed".into()), &Log::none());
        assert!(until(|| !fake.seen.http.lock().unwrap().is_empty()));
        switch.set(None);
        assert!(until(|| fake.seen.open.load(Ordering::SeqCst) == 0), "it stays open");
        assert_eq!(spend.total(), 0.0, "it waited for the warm-up");
        assert!(until(|| spend.total() > 0.0), "nobody counts what the warm-up cost");
    }

    #[test]
    fn nothing_goes_out_of_a_model_that_has_left() {
        let fake = Fake::start(true, |_| reply_events("r", "done"));
        let model = client(&fake, Arc::new(Spend::in_memory(0.0)));
        model.open();
        assert!(until(|| fake.seen.open.load(Ordering::SeqCst) == 1));
        model.leave();
        let mut sink = Collect::default();
        model.respond(&order(), &Log::none(), &AtomicBool::new(false), &ReplyBox::default(), &mut sink).unwrap();
        model.prime(&ModelOptions::default(), Arc::new("fixed".into()), &Log::none());
        model.open();
        sleep_ms(200.0);
        assert!(sink.lines.is_empty() && fake.seen.socket.lock().unwrap().is_empty() && fake.seen.http.lock().unwrap().is_empty());
        assert_eq!(fake.seen.open.load(Ordering::SeqCst), 0);
    }
}
