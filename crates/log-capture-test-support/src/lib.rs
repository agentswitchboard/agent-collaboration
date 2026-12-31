//! Captures every log event of a test process, at every level and from every crate.
//!
//! Install it once per process: nextest runs each case in its own. Events from other threads
//! are captured too, which a thread's own subscriber would miss.

use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, Mutex, PoisonError},
};

use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};
use tracing_subscriber::{
    Layer,
    layer::{Context, SubscriberExt},
};

#[cfg(test)]
#[path = "captured_log_test.rs"]
mod tests;

#[derive(Clone, Default)]
pub struct CapturedLog(Arc<Mutex<Vec<Fields>>>);

#[derive(Clone, Default)]
struct Fields(BTreeMap<String, String>);

impl CapturedLog {
    /// # Panics
    /// When this process already has a subscriber: the test would then miss events.
    #[must_use]
    #[expect(clippy::expect_used, reason = "a missed event would pass a test")]
    pub fn install_for_process() -> Self {
        let captured = Self::default();
        let subscriber = tracing_subscriber::registry().with(captured.clone());
        tracing::subscriber::set_global_default(subscriber)
            .expect("one captured log per process; run the case under nextest");
        captured
    }

    /// One line for each event that has a `step`: the step, then its other fields by name,
    /// without the message. For example `save_login failure_kind=busy http_status=503`.
    #[must_use]
    pub fn steps(&self) -> Vec<String> {
        self.records()
            .into_iter()
            .filter_map(|mut fields| {
                let mut line = fields.0.remove("step")?;
                fields.0.remove("message");
                for (name, value) in fields.0 {
                    line.push_str(&format!(" {name}={value}"));
                }
                Some(line)
            })
            .collect()
    }

    /// Fails when any captured field, of any event or span, contains one of `secrets`. Names
    /// the secret and never prints it.
    ///
    /// # Panics
    /// Also when nothing was captured, or a secret is empty: neither would prove anything.
    pub fn assert_free_of(&self, secrets: &[(&str, &str)]) {
        let records = self.records();
        assert!(!records.is_empty(), "no event was captured");
        for (name, secret) in secrets {
            assert!(!secret.is_empty(), "{name} is empty");
            let leaked = records
                .iter()
                .any(|fields| fields.0.values().any(|value| value.contains(secret)));
            assert!(!leaked, "the log contains {name}");
        }
    }

    fn records(&self) -> Vec<Fields> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn keep(&self, record: impl FnOnce(&mut Fields)) {
        let mut fields = Fields::default();
        record(&mut fields);
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(fields);
    }
}

impl<S: Subscriber> Layer<S> for CapturedLog {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        self.keep(|fields| event.record(fields));
    }

    fn on_new_span(&self, attributes: &Attributes<'_>, _: &Id, _: Context<'_, S>) {
        self.keep(|fields| attributes.record(fields));
    }

    fn on_record(&self, _: &Id, values: &Record<'_>, _: Context<'_, S>) {
        self.keep(|fields| values.record(fields));
    }
}

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.0.insert(field.name().to_owned(), format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().to_owned(), value.to_owned());
    }
}
