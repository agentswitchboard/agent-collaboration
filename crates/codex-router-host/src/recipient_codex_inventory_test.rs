use super::{CodexSessionInventory, SessionId, SessionInventory, SessionInventoryAnswer};
use collaboration_runtime::{NativeGenerationGate, UnmaterializedThreadHolder};
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use std::sync::Arc;

#[tokio::test]
async fn large_catalog_lookup_needs_only_the_active_thread_key() {
    let home = tempfile::tempdir().unwrap();
    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(home.path().join("state_5.sqlite"))
            .create_if_missing(true),
    )
    .await
    .unwrap();
    // Omit the page index and listing columns so a return to pagination cannot pass.
    sqlx::raw_sql(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER, first_user_message TEXT);
         WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM ids WHERE n < 20000)
         INSERT INTO threads SELECT printf('019f0000-0000-7000-8000-%012d', n),
             n = 2, printf('%03072d', n) FROM ids;",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    let inventory = CodexSessionInventory::new(
        home.path().to_owned(),
        Arc::new(UnmaterializedThreadHolder::new()),
        NativeGenerationGate::default(),
    );
    for (number, expected) in [
        (1, SessionInventoryAnswer::Complete(1)),
        (2, SessionInventoryAnswer::AtLeast(0)),
        (20001, SessionInventoryAnswer::AtLeast(0)),
    ] {
        let id: SessionId = format!("019f0000-0000-7000-8000-{number:012}")
            .parse()
            .unwrap();
        assert_eq!(inventory.lookup_session(&id).await, expected, "{number}");
        let plan = sqlx::query(
            "EXPLAIN QUERY PLAN SELECT 1 FROM threads WHERE id = ? AND archived = 0 LIMIT 1",
        )
        .bind(id.as_str())
        .fetch_all(&mut connection)
        .await
        .unwrap();
        let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
        assert!(
            details.iter().any(|line| line
                .contains("SEARCH threads USING INDEX sqlite_autoindex_threads_1 (id=?)")),
            "{details:?}"
        );
        assert!(
            !details.iter().any(|line| line.contains("SCAN threads")),
            "{details:?}"
        );
    }
    connection.close().await.unwrap();
}

#[derive(Default, Clone)]
struct CapturedEvents(Arc<std::sync::Mutex<Vec<(tracing::Level, String)>>>);

struct FieldText(String);

impl tracing::field::Visit for FieldText {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write;
        let _ = write!(&mut self.0, "{}={value:?} ", field.name());
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for CapturedEvents {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = FieldText(String::new());
        event.record(&mut fields);
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), fields.0));
    }
}

#[tokio::test]
async fn dead_app_server_alternating_known_and_unknown_sessions_logs_only_once() {
    use tracing_subscriber::layer::SubscriberExt;

    let home = tempfile::tempdir().unwrap();
    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(home.path().join("state_5.sqlite"))
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER);
         INSERT INTO threads VALUES ('019f0000-0000-7000-8000-000000000001', 0);",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection.close().await.unwrap();

    let captured = CapturedEvents::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(captured.clone()));

    let inventory = CodexSessionInventory::new(
        home.path().to_owned(),
        Arc::new(UnmaterializedThreadHolder::new()),
        NativeGenerationGate::default(),
    );
    let known_stored: SessionId = "019f0000-0000-7000-8000-000000000001".parse().unwrap();
    let unknown_uuid: SessionId = "019f0000-0000-7000-8000-000000009999".parse().unwrap();
    let non_uuid: SessionId = "claude-non-uuid-session".parse().unwrap();

    // Alternate unknown UUIDs, known stored threads, and non-UUID sessions with a dead app-server:
    // only the app-server itself answering may clear app_server_readability.
    for (id, expected) in [
        (&unknown_uuid, SessionInventoryAnswer::AtLeast(0)),
        (&known_stored, SessionInventoryAnswer::Complete(1)),
        (&non_uuid, SessionInventoryAnswer::Complete(0)),
        (&unknown_uuid, SessionInventoryAnswer::AtLeast(0)),
        (&known_stored, SessionInventoryAnswer::Complete(1)),
        (&non_uuid, SessionInventoryAnswer::Complete(0)),
        (&unknown_uuid, SessionInventoryAnswer::AtLeast(0)),
    ] {
        assert_eq!(inventory.lookup_session(id).await, expected, "{id}");
    }

    let events = captured.0.lock().unwrap().clone();
    assert_eq!(
        events.len(),
        1,
        "dead app-server must log once without flapping on known or non-UUID lookups: {events:?}"
    );
    assert_eq!(events[0].0, tracing::Level::WARN);
    assert!(
        events[0].1.contains("program=\"codex_app_server\""),
        "{}",
        events[0].1
    );
    assert!(
        events[0].1.contains("failure=\"app_server_unavailable\""),
        "{}",
        events[0].1
    );
}
