//! The model behind a switch. The brain and what learns keep this one for as long as the app runs; what is behind it can
//! be another (a new key) or nobody, while the app is on hold: then no request goes out and no connection stays open.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use crate::core::clock::sleep_ms;
use crate::core::log::Log;
use crate::core::model::{Model, ModelError, ModelOptions, ReplyBox, ReplySink, Request, TextRequest};
use crate::openai::reply;

/// How often something that waits looks whether it is still wanted.
const LOOK_MS: u64 = 250;
/// How often a request that learns looks whether the app was put on hold.
const CUT_MS: f64 = 50.0;

pub struct Switch {
    model: Mutex<Option<Arc<dyn Model>>>,
    changed: Condvar,
}

impl Switch {
    pub fn new(model: Arc<dyn Model>) -> Arc<Switch> {
        Arc::new(Switch { model: Mutex::new(Some(model)), changed: Condvar::new() })
    }

    /// Another model from the next request on, or nobody. The old one closes its connection when it is dropped.
    pub fn set(&self, model: Option<Arc<dyn Model>>) {
        let old = std::mem::replace(&mut *self.lock(), model);
        self.changed.notify_all();
        // Outside the lock: closing a connection takes its time.
        drop(old);
    }

    fn lock(&self) -> MutexGuard<'_, Option<Arc<dyn Model>>> {
        self.model.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn now(&self) -> Option<Arc<dyn Model>> {
        self.lock().clone()
    }

    fn is(&self, model: &Arc<dyn Model>) -> bool {
        self.lock().as_ref().is_some_and(|now| Arc::ptr_eq(now, model))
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
        match self.now() {
            Some(model) => model.respond(request, log, cancel, reply, sink),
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
        let model = {
            let mut model = self.lock();
            loop {
                if cancel.load(Ordering::SeqCst) {
                    return Err(cancelled());
                }
                if let Some(model) = &*model {
                    break model.clone();
                }
                model = self.changed.wait_timeout(model, Duration::from_millis(LOOK_MS)).map(|(m, _)| m).unwrap_or_else(|e| e.into_inner().0);
            }
        };
        let (cut, done) = (AtomicBool::new(false), AtomicBool::new(false));
        std::thread::scope(|threads| {
            threads.spawn(|| {
                while !done.load(Ordering::SeqCst) {
                    if cancel.load(Ordering::SeqCst) || !self.is(&model) {
                        return cut.store(true, Ordering::SeqCst);
                    }
                    sleep_ms(CUT_MS);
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
    use crate::core::clock::now_ms;
    use crate::core::model::ScriptedModel;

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
}
