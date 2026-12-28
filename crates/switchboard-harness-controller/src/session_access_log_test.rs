use super::*;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tracing::{
    Event, Level, Metadata, Subscriber,
    span::{Attributes, Id, Record},
};

type Fields = BTreeMap<String, String>;

#[derive(Clone, Default)]
struct AccessEvents(Arc<Mutex<Vec<(Level, Fields)>>>);

impl Subscriber for AccessEvents {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target() == "session_access"
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields::new();
        event.record(
            &mut |key: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                fields.insert(key.name().to_owned(), format!("{value:?}"));
            },
        );
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), fields));
    }
}

impl AccessEvents {
    // Exact fields and values exclude extra credentials, digests and paths.
    fn assert_line(&self, level: Level, message: &str, extra: &[(&str, &str)]) {
        let mut expected = Fields::from([
            ("message".to_owned(), message.to_owned()),
            ("session_id".to_owned(), format!("{:?}", "the-session")),
        ]);
        for &(key, value) in extra {
            expected.insert(key.to_owned(), value.to_owned());
        }
        assert_eq!(
            std::mem::take(&mut *self.0.lock().unwrap()),
            [(level, expected)]
        );
    }
}

#[test]
fn session_access_events_have_only_the_contract_fields_and_levels() {
    let session = SessionId::try_from("the-session".to_owned()).unwrap();
    let capture = AccessEvents::default();
    let _subscriber = tracing::subscriber::set_default(capture.clone());
    for (failure, reason) in [
        (TaskFailure::ExecutorStopped, "executorStopped"),
        (TaskFailure::Panicked, "panicked"),
        (TaskFailure::Cancelled, "cancelled"),
    ] {
        for (outcome, message) in [
            (TaskRecovery::Replaced, "session task replaced"),
            (
                TaskRecovery::Lost,
                "session task lost without a replacement",
            ),
        ] {
            task_recovery(&session, failure, outcome, true, SaveStatus::default());
            capture.assert_line(
                Level::WARN,
                message,
                &[
                    ("reason", &format!("{reason:?}")),
                    ("turn_running", "true"),
                    ("waiting_publications", "0"),
                    ("oldest_unsaved_ms", "0"),
                ],
            );
        }
    }

    let shutdown = CancellationToken::new();
    for (ending, level, cause) in [
        (AccessEnd::TaskEnded, Level::WARN, "taskEnded"),
        (
            RouteRetirement::ConnectionLost.into(),
            Level::WARN,
            "connectionLost",
        ),
        (RouteRetirement::RunLost.into(), Level::WARN, "runLost"),
        (
            RouteRetirement::RestoreFailed.into(),
            Level::WARN,
            "restoreFailed",
        ),
        (
            AccessEnd::ActivationRefused,
            Level::WARN,
            "activationRefused",
        ),
        (RouteRetirement::Closed.into(), Level::INFO, "closed"),
        (AccessEnd::EndedByCentral, Level::INFO, "endedByCentral"),
    ] {
        access_revoked(&session, ending, true, &shutdown);
        access_revoked(&session, ending, false, &shutdown);
        capture.assert_line(
            level,
            "session access revoked",
            &[("cause", &format!("{cause:?}"))],
        );
    }
    shutdown.cancel();
    access_revoked(&session, AccessEnd::TaskEnded, true, &shutdown);
    assert!(capture.0.lock().unwrap().is_empty());

    let backlog = SaveStatus {
        unsaved: 2,
        lost: 1,
        oldest_unsaved_ms: 10_000,
        trouble: None,
    };
    waiting_for_records(&session, backlog);
    capture.assert_line(
        Level::WARN,
        "session stop waits for unsaved records",
        &[
            ("waiting_publications", "2"),
            ("oldest_unsaved_ms", "10000"),
            ("reason", "\"notSavedYet\""),
        ],
    );
    stopped_with_unsaved_records(session.clone(), backlog);
    capture.assert_line(
        Level::WARN,
        "session stopped with unsaved records",
        &[
            ("waiting_publications", "2"),
            ("refused_publications", "1"),
            ("oldest_unsaved_ms", "10000"),
            ("reason", "\"notSavedYet\""),
        ],
    );
    stopped_with_unsaved_records(
        session.clone(),
        SaveStatus {
            lost: 2,
            ..Default::default()
        },
    );
    capture.assert_line(
        Level::WARN,
        "session stopped with unsaved records",
        &[
            ("waiting_publications", "0"),
            ("refused_publications", "2"),
            ("oldest_unsaved_ms", "0"),
            ("reason", "\"alreadyLost\""),
        ],
    );
    saved_waiting_records(session);
    capture.assert_line(Level::INFO, "session saved its waiting records", &[]);
}
