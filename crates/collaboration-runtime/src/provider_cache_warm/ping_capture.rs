//! Capture structured completion events on the current test runtime.
use std::sync::{Arc, Mutex};
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context, prelude::*};

#[derive(Default)]
struct Fields {
    event: String,
    outcome: String,
}
impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "event" => self.event = value.to_owned(),
            "outcome" => self.outcome = value.to_owned(),
            _ => {}
        }
    }
    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

#[derive(Clone, Default)]
pub(super) struct PingCapture(Arc<Mutex<Vec<String>>>);
impl<S: Subscriber> Layer<S> for PingCapture {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() != "keep_warm_ping" {
            return;
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        if fields.event == "keep_warm_ping_completed" {
            self.0.lock().unwrap().push(fields.outcome);
        }
    }
}
impl PingCapture {
    pub(super) fn install() -> (Self, tracing::subscriber::DefaultGuard) {
        let capture = Self::default();
        let guard =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(capture.clone()));
        (capture, guard)
    }
    pub(super) fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}
