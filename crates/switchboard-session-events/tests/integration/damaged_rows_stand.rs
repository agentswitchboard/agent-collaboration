//! One log file with several sessions, a writer on it, and a second connection that damages
//! rows as another build or a damaged file would.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use router_clock::{ManualClock, RuntimeClock};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_events::{
    RecordingBudget, SessionLogCommitFailure, SessionLogCommitted, SessionLogWriter,
    SessionLogWriterTask,
};
use switchboard_session_log::{
    NewSessionLogEvent, SESSION_LOG_FILE_NAME, SessionLogEventPayload, SessionLogKey,
    SessionLogSessionInput,
};
use tokio::{sync::oneshot, task::JoinHandle};
use tokio_util::sync::CancellationToken;

pub type SaveAnswer = oneshot::Receiver<Result<SessionLogCommitted, SessionLogCommitFailure>>;

pub struct LogFile {
    _folder: tempfile::TempDir,
    pub path: PathBuf,
}

impl LogFile {
    pub fn new() -> Self {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join(SESSION_LOG_FILE_NAME);
        Self {
            _folder: folder,
            path,
        }
    }

    pub async fn open(&self) -> (Arc<SessionLogWriter>, SessionLogWriterTask) {
        let clock: Arc<dyn RuntimeClock> = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        SessionLogWriter::open(&self.path, clock, RecordingBudget::default())
            .await
            .expect("open writer")
    }

    /// A writer whose start has run and whose task has not begun, so requests wait together.
    pub async fn started(&self) -> (Arc<SessionLogWriter>, SessionLogWriterTask) {
        let (writer, task) = self.open().await;
        writer.run_startup_recovery().await.expect("start");
        (writer, task)
    }

    pub async fn raw(&self) -> SqliteConnection {
        raw_connection(&self.path).await
    }

    /// Runs one statement; `$H` is `session`'s history and `$S` its log id.
    pub async fn damage(&self, session: &str, statement: &str) {
        let mut raw = self.raw().await;
        let (log_id, history_id): (String, String) = sqlx::query_as(
            "SELECT session_log_id, current_history_id FROM session_headers WHERE session_key = ?",
        )
        .bind(session)
        .fetch_one(&mut raw)
        .await
        .expect("header");
        let statement = statement
            .replace("$H", &format!("'{history_id}'"))
            .replace("$S", &format!("'{log_id}'"));
        sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
            .execute(&mut raw)
            .await
            .expect("damage");
        raw.close().await.expect("close");
    }

    pub async fn count(&self, statement: &'static str) -> i64 {
        let mut raw = self.raw().await;
        let count = sqlx::query_scalar(statement)
            .fetch_one(&mut raw)
            .await
            .expect("count");
        raw.close().await.expect("close");
        count
    }
}

async fn raw_connection(path: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .foreign_keys(false)
            .busy_timeout(Duration::ZERO),
    )
    .await
    .expect("second connection")
}

pub struct RunningWriter {
    stop: CancellationToken,
    task: JoinHandle<()>,
}

impl RunningWriter {
    pub fn spawn(task: SessionLogWriterTask) -> Self {
        let stop = CancellationToken::new();
        Self {
            task: tokio::spawn(task.run(stop.clone())),
            stop,
        }
    }

    pub async fn finish(self, writer: Arc<SessionLogWriter>) {
        self.stop.cancel();
        self.task.await.expect("the writer's task never panics");
        writer
            .close_log(&CancellationToken::new())
            .await
            .expect("close");
    }
}

pub fn input(name: &str) -> SessionLogSessionInput {
    SessionLogSessionInput {
        session_key: SessionLogKey::new(name),
        agent_kind: None,
        agent_session_id: None,
    }
}

pub fn turn_started(writer: &SessionLogWriter, turn: &str) -> NewSessionLogEvent {
    writer.new_event(SessionLogEventPayload::TurnStarted {
        turn_id: turn.parse().expect("turn"),
    })
}

pub fn submit(writer: &SessionLogWriter, session: &str, turn: &str) -> SaveAnswer {
    writer
        .submit_events(
            SessionLogKey::new(session),
            Some(input(session)),
            vec![turn_started(writer, turn)],
        )
        .expect("queued")
}

/// The turns `session` has saved, each at its number.
pub async fn saved_turns(writer: &SessionLogWriter, session: &str) -> Vec<(u64, String)> {
    let head = writer
        .head(&SessionLogKey::new(session))
        .await
        .expect("head")
        .expect("session");
    writer
        .events_after(&head.history_id, 0, 1_000)
        .await
        .expect("events")
        .into_iter()
        .filter_map(|event| match event.record.payload {
            SessionLogEventPayload::TurnStarted { turn_id } => {
                Some((event.event_number, turn_id.as_str().to_owned()))
            }
            _ => None,
        })
        .collect()
}

/// Every log line of this thread's work, as its level, message and fields.
#[derive(Clone, Default)]
pub struct LogLines(Arc<Mutex<Vec<String>>>);

impl LogLines {
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().expect("lines"))
    }
}

impl tracing::Subscriber for LogLines {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().starts_with("switchboard")
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = event.metadata().level().to_string();
        event.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                write!(line, " {}={value:?}", field.name()).expect("a String takes every write");
            },
        );
        self.0.lock().expect("lines").push(line);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
