//! Real SQLite writer, connections and event inputs for V25.
use router_clock::{ManualClock, RuntimeClock};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{path::Path, sync::Arc, time::Duration};
use switchboard_session_events::{RecordingBudget, SessionLogCommitFailure, SessionLogWriter};
use switchboard_session_log::{
    SessionLogEventPayload, SessionLogKey, SessionLogSessionInput, SessionLogStore,
};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder,
};
use tokio_util::sync::CancellationToken;

pub(super) fn session_input() -> SessionLogSessionInput {
    SessionLogSessionInput {
        session_key: SessionLogKey::new("faults"),
        agent_kind: None,
        agent_session_id: None,
    }
}

pub(super) fn clock() -> Arc<dyn RuntimeClock> {
    Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH))
}

pub(super) async fn running_writer(
    store: SessionLogStore,
) -> (Arc<SessionLogWriter>, CancellationToken) {
    let (writer, task) = SessionLogWriter::with_store(store, clock(), RecordingBudget::default());
    writer.run_startup_recovery().await.expect("repair");
    let stop = CancellationToken::new();
    tokio::spawn(task.run(stop.clone()));
    (writer, stop)
}

/// A running writer and the one injected clock it reads.
pub(super) async fn running_writer_on_clock(
    store: SessionLogStore,
) -> (Arc<SessionLogWriter>, CancellationToken, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, task) = SessionLogWriter::with_store(
        store,
        Arc::clone(&clock) as Arc<dyn RuntimeClock>,
        RecordingBudget::default(),
    );
    writer.run_startup_recovery().await.expect("repair");
    let stop = CancellationToken::new();
    tokio::spawn(task.run(stop.clone()));
    (writer, stop, clock)
}

pub(super) async fn start_turn(
    writer: &SessionLogWriter,
    turn: &str,
) -> Result<Vec<u64>, SessionLogCommitFailure> {
    let session = session_input();
    writer
        .commit_events(
            session.session_key.clone(),
            Some(session),
            vec![writer.new_event(SessionLogEventPayload::TurnStarted {
                turn_id: turn.parse().expect("turn id"),
            })],
        )
        .await
        .map(|committed| {
            committed
                .events
                .iter()
                .map(|event| event.event_number)
                .collect()
        })
}

pub(super) async fn saved_kinds(writer: &SessionLogWriter) -> Vec<(u64, String)> {
    let head = writer
        .head(&session_input().session_key)
        .await
        .expect("head is readable")
        .expect("session log");
    writer
        .events_after(&head.history_id, 0, 100)
        .await
        .expect("events are readable")
        .into_iter()
        .map(|event| (event.event_number, event.record.payload.kind().to_owned()))
        .collect()
}

pub(super) async fn other_connection(path: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .busy_timeout(Duration::ZERO),
    )
    .await
    .expect("second connection")
}

pub(super) fn long_reply(text: &str) -> Item {
    Item {
        id: "long-reply".parse().expect("item id"),
        turn: Some("turn-1".parse().expect("turn id")),
        order: ItemOrder::from(1),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().expect("group id"),
                order: ItemOrder::from(1),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    }
}

type Gate = (
    tokio::sync::oneshot::Sender<()>,
    std::sync::mpsc::Receiver<()>,
);

#[derive(Default)]
pub(super) struct StoreGate(Arc<std::sync::Mutex<Option<Gate>>>);

impl StoreGate {
    pub(super) async fn open(
        &self,
        path: &Path,
        held_point: switchboard_session_log::SessionLogFaultPoint,
    ) -> SessionLogStore {
        let gate = self.0.clone();
        SessionLogStore::open(path)
            .await
            .expect("open")
            .with_probe(Box::new(move |point| {
                if point == held_point {
                    let armed = gate.lock().expect("gate").take();
                    if let Some((entered, resume)) = armed {
                        let _ = entered.send(());
                        let _ = resume.recv();
                    }
                }
            }))
    }

    pub(super) fn arm(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (entered, held) = tokio::sync::oneshot::channel();
        let (release, resume) = std::sync::mpsc::channel();
        *self.0.lock().expect("gate") = Some((entered, resume));
        (held, release)
    }
}
