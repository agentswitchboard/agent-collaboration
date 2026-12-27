use std::sync::{Arc, Mutex};

use tracing::{Event, Level, Subscriber};
use tracing_subscriber::{Layer, layer::Context, layer::SubscriberExt};

use super::InventoryReadabilityLog;

#[derive(Default, Clone)]
struct CapturedEvents(Arc<Mutex<Vec<(Level, String)>>>);

impl CapturedEvents {
    fn snapshot(&self) -> Vec<(Level, String)> {
        self.0.lock().unwrap().clone()
    }
}

struct MessageVisitor(String);

impl tracing::field::Visit for MessageVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write;
        let _ = write!(&mut self.0, "{}={value:?} ", field.name());
    }
}

impl<S: Subscriber> Layer<S> for CapturedEvents {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut visitor = MessageVisitor(String::new());
        event.record(&mut visitor);
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), visitor.0));
    }
}

#[test]
fn logs_only_on_unreadable_and_recovered_transitions_not_every_call() {
    let captured = CapturedEvents::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(captured.clone()));

    let log = InventoryReadabilityLog::new("codex");
    // Initial healthy reads emit nothing.
    log.record_readable();
    log.record_readable();
    assert!(captured.snapshot().is_empty());

    // Repeated identical failures emit exactly one WARN naming program and failure kind.
    log.record_unreadable("app_server_unavailable");
    log.record_unreadable("app_server_unavailable");
    log.record_unreadable("app_server_unavailable");
    let events = captured.snapshot();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].0, Level::WARN);
    assert!(events[0].1.contains("program=\"codex\""), "{}", events[0].1);
    assert!(
        events[0].1.contains("failure=\"app_server_unavailable\""),
        "{}",
        events[0].1
    );

    // Becoming readable again emits exactly one INFO; subsequent reads stay quiet.
    log.record_readable();
    log.record_readable();
    let events = captured.snapshot();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[1].0, Level::INFO);
    assert!(events[1].1.contains("program=\"codex\""), "{}", events[1].1);
    assert!(
        events[1]
            .1
            .contains("previous_failure=\"app_server_unavailable\""),
        "{}",
        events[1].1
    );

    // Becoming unreadable again emits one fresh WARN.
    log.record_unreadable("stored_catalog_open_failed");
    let events = captured.snapshot();
    assert_eq!(events.len(), 3, "{events:?}");
    assert_eq!(events[2].0, Level::WARN);
    assert!(
        events[2]
            .1
            .contains("failure=\"stored_catalog_open_failed\""),
        "{}",
        events[2].1
    );
}

#[test]
fn dropping_pending_read_logs_no_answer_in_time_once_and_recovers_on_readable() {
    let captured = CapturedEvents::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(captured.clone()));

    let log = InventoryReadabilityLog::new("codex_app_server");

    // A completed guard emits nothing on its own.
    let finished = log.track_pending();
    finished.finish();
    log.record_readable();
    assert!(captured.snapshot().is_empty());

    // Dropping unfinished twice logs one WARN for "no_answer_in_time".
    drop(log.track_pending());
    drop(log.track_pending());
    let events = captured.snapshot();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].0, Level::WARN);
    assert!(
        events[0].1.contains("program=\"codex_app_server\""),
        "{}",
        events[0].1
    );
    assert!(
        events[0].1.contains("failure=\"no_answer_in_time\""),
        "{}",
        events[0].1
    );

    // A subsequent completed read logs one INFO recovery.
    let recovered = log.track_pending();
    recovered.finish();
    log.record_readable();
    log.record_readable();
    let events = captured.snapshot();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[1].0, Level::INFO);
    assert!(
        events[1]
            .1
            .contains("previous_failure=\"no_answer_in_time\""),
        "{}",
        events[1].1
    );
}
