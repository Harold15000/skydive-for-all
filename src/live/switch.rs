//! The model behind a switch. The brain and what learns keep this one for as long as the app runs; what is behind it can
//! be another (a new key) or nobody, while the app is on hold: then no request goes out and no connection stays open.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use crate::core::clock::now_ms;
use crate::core::log::Log;
use crate::core::model::{Model, ModelError, ModelOptions, ReplyBox, ReplySink, Request, ScriptedModel, TextRequest};
use crate::core::reflect::BATCH;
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

/// Whether the user wants the app to learn from what it does.
type Learns = Box<dyn Fn() -> bool + Send + Sync>;

pub struct Switch {
    model: Mutex<Place>,
    changed: Condvar,
    /// Without it (tests), always.
    learns: OnceLock<Learns>,
    /// The user has made it forget something, and has asked for nothing since.
    forgotten: AtomicBool,
    /// How many tasks of before that are still to come: they go together with the ones that they ask for next.
    waiting: AtomicUsize,
    /// The app is on hold, whoever is there.
    held: AtomicBool,
    /// How many times it has been.
    holds: AtomicUsize,
}

impl Switch {
    pub fn new(model: Arc<dyn Behind>) -> Arc<Switch> {
        Arc::new(Switch {
            model: Mutex::new(Some(model)),
            changed: Condvar::new(),
            learns: OnceLock::new(),
            forgotten: AtomicBool::new(false),
            waiting: AtomicUsize::new(0),
            held: AtomicBool::new(false),
            holds: AtomicUsize::new(0),
        })
    }

    /// The app is on hold from this moment, or no more: the model itself leaves, or comes, a little later (`set`). An order that was
    /// being prepared does not go out, not even afterwards: it carries the screen of before.
    pub fn hold(&self, on: bool) {
        let _model = self.lock();
        self.held.store(on, Ordering::SeqCst);
        self.holds.fetch_add(usize::from(on), Ordering::SeqCst);
        self.changed.notify_all();
    }

    fn is_held(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }

    pub fn learn_while(&self, wanted: Learns) {
        let _ = self.learns.set(wanted);
    }

    /// Nothing is learned any more from what was asked until now, nor from the tasks that wait for their turn.
    pub fn forget(&self, waiting: usize) {
        let _model = self.lock();
        self.forgotten.store(true, Ordering::SeqCst);
        self.waiting.fetch_max(waiting, Ordering::SeqCst);
        self.changed.notify_all();
    }

    /// Whoever calls has emptied the queue: no task of before is to come.
    pub fn none_waits(&self) {
        let _model = self.lock();
        self.waiting.store(0, Ordering::SeqCst);
    }

    fn may_learn(&self) -> bool {
        !self.forgotten.load(Ordering::SeqCst) && self.learns.get().is_none_or(|wanted| wanted())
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
        self.lock().clone().filter(|_| !self.is_held())
    }

    /// The model of now or, with nobody there, the one that comes in the next `ms`. None also if it is not wanted any more.
    fn coming(&self, is_over: &dyn Fn() -> bool, ms: f64) -> Place {
        let until = now_ms() + ms;
        let mut model = self.lock();
        while (model.is_none() || self.is_held()) && !is_over() && now_ms() < until {
            model = self.wait(model);
        }
        model.clone().filter(|_| !is_over() && !self.is_held())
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
        let holds = self.holds.load(Ordering::SeqCst);
        {
            let _model = self.lock();
            self.forgotten.store(self.waiting.load(Ordering::SeqCst) > 0, Ordering::SeqCst);
        }
        let is_over = || cancel.load(Ordering::SeqCst) || self.is_held() || self.holds.load(Ordering::SeqCst) != holds;
        match self.coming(&is_over, COMING_MS) {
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

    /// What learns can wait: with the app on hold it goes on afterwards, and one that had already gone out is cut. Whoever asks
    /// tries again what was «cancelled», also after waiting here: meanwhile the user can have put off limits a monitor that is in
    /// the request. But not what the user does not want to be learned from: that ends here.
    fn reflect(&self, request: &TextRequest, log: &Log, cancel: &AtomicBool) -> Result<String, ModelError> {
        let is_over = || cancel.load(Ordering::SeqCst) || !self.may_learn();
        let why = || {
            if self.may_learn() {
                return ModelError::new("cancelled", "");
            }
            // The tasks of this request do not come back.
            let _model = self.lock();
            self.waiting.store(self.waiting.load(Ordering::SeqCst).saturating_sub(BATCH), Ordering::SeqCst);
            ModelError::new("forgotten", "")
        };
        let Some(model) = self.now().filter(|_| !is_over()) else {
            self.coming(&is_over, f64::INFINITY);
            return Err(why());
        };
        let (cut, done) = (AtomicBool::new(false), AtomicBool::new(false));
        std::thread::scope(|threads| {
            threads.spawn(|| {
                let mut now = self.lock();
                while !done.load(Ordering::SeqCst) {
                    if is_over() || self.is_held() || !now.as_ref().is_some_and(|now| Arc::ptr_eq(now, &model)) {
                        return cut.store(true, Ordering::SeqCst);
                    }
                    now = self.wait(now);
                }
            });
            let result = model.reflect(request, log, &cut);
            done.store(true, Ordering::SeqCst);
            // Whatever a connection says when it is cut, it was cut.
            if !self.may_learn() || result.is_err() && cut.load(Ordering::SeqCst) { Err(why()) } else { result }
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

        // It waits until the app goes on, and then it is asked for again: what it carried is of before.
        let waiting = switch.clone();
        let ask = move || waiting.reflect(&learn("b"), &Log::none(), &AtomicBool::new(false));
        let thread = std::thread::spawn(move || (ask(), ask()));
        sleep_ms(60.0);
        assert!(!thread.is_finished());
        switch.set(Some(model.clone()));
        let (first, again) = thread.join().unwrap();
        assert_eq!((first.unwrap_err().code.as_str(), again.unwrap().as_str()), ("cancelled", "learned"));
        assert_eq!(model.reflections.lock().unwrap().len(), 1);
    }

    /// It carries the screen of before the pause, and nobody has asked for it again.
    #[test]
    fn an_order_of_before_the_pause_never_goes_out() {
        let model = Arc::new(ScriptedModel::new(|_| vec!["done".into()]));
        let switch = Switch::new(model.clone());
        let ask = |switch: &Switch| {
            switch.respond(&order(), &Log::none(), &AtomicBool::new(false), &ReplyBox::default(), &mut Collect::default())
        };
        // The model has not left yet, as while a microphone is closing.
        switch.hold(true);
        let began = now_ms();
        assert_eq!(ask(&switch).unwrap_err().code, "paused");
        switch.prime(&ModelOptions::default(), Arc::new("fixed".into()), &Log::none());
        assert!(now_ms() - began < 1000.0 && model.primed.lock().unwrap().is_empty());
        switch.hold(false);
        assert!(ask(&switch).is_ok());

        // It was waiting for the model of another key when the pause came, and the app goes on at once.
        switch.set(None);
        // An order undoes this as it comes in.
        switch.forget(0);
        let waiting = switch.clone();
        let thread = std::thread::spawn(move || ask(&waiting));
        assert!(until(|| !switch.forgotten.load(Ordering::SeqCst)));
        switch.hold(true);
        switch.hold(false);
        switch.set(Some(model.clone()));
        assert_eq!(thread.join().unwrap().unwrap_err().code, "paused");
        assert!(ask(&switch).is_ok());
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

    /// The memory turned off, or what was asked forgotten: while it waits on hold, with the answer on its way and before that.
    #[test]
    fn what_the_user_does_not_want_learned_is_not_asked_again() {
        for (on_hold, by_forgetting) in [(true, false), (true, true), (false, false), (false, true)] {
            let model = Arc::new(learner(20_000.0));
            let switch = Switch::new(model.clone());
            let wanted = Arc::new(AtomicBool::new(true));
            let (learning, asked) = (switch.clone(), wanted.clone());
            switch.learn_while(Box::new(move || asked.load(Ordering::SeqCst)));
            if on_hold {
                switch.set(None);
            }
            let began = now_ms();
            let thread = std::thread::spawn(move || learning.reflect(&learn("a"), &Log::none(), &AtomicBool::new(false)));
            sleep_ms(60.0);
            if by_forgetting {
                switch.forget(0);
            } else {
                wanted.store(false, Ordering::SeqCst);
            }
            assert_eq!(thread.join().unwrap().unwrap_err().code, "forgotten");
            assert!(now_ms() - began < 10_000.0);
            switch.set(Some(model.clone()));
            assert_eq!(switch.reflect(&learn("b"), &Log::none(), &AtomicBool::new(false)).unwrap_err().code, "forgotten");
            assert_eq!(model.reflections.lock().unwrap().len(), usize::from(!on_hold));
        }
    }

    #[test]
    fn what_is_asked_after_forgetting_is_learned_from() {
        let switch = Switch::new(Arc::new(learner(0.0)));
        let learns = |text| switch.reflect(&learn(text), &Log::none(), &AtomicBool::new(false)).is_ok();
        let ask = || {
            switch.respond(&order(), &Log::none(), &AtomicBool::new(false), &ReplyBox::default(), &mut Collect::default()).unwrap();
        };
        switch.forget(0);
        assert!(!learns("before"));
        ask();
        assert!(learns("after"));
        // The tasks of before that were still waiting go in the first requests, and the last one with the next task.
        switch.forget(BATCH + 1);
        for request in ["before", "before and after"] {
            ask();
            assert!(!learns(request));
        }
        ask();
        assert!(learns("after"));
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
