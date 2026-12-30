use super::{CodexSessionInventory, SessionId, SessionInventory, SessionInventoryAnswer};
use collaboration_protocol::SessionRef;
use collaboration_runtime::{
    CodexBackendDirectory, CodexBackendRefusal, CodexBackendUse, CodexCatalogue,
    NativeControlBackend, NativeGenerationGate, UnmaterializedThreadHolder,
};
use futures_util::future::BoxFuture;
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{path::Path, sync::Arc};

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
        collaboration_runtime::NativeControlBackend::shared_for_test(
            home.path(),
            NativeGenerationGate::default(),
        ),
        Arc::new(UnmaterializedThreadHolder::new()),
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

/// Two Codex folders, and an account whose server is stopped.
struct StoppedAccount {
    shared: NativeControlBackend,
    account: tempfile::TempDir,
}
impl CodexBackendDirectory for StoppedAccount {
    fn shared(&self) -> &NativeControlBackend {
        &self.shared
    }
    fn for_session<'a>(
        &'a self,
        _: &'a SessionRef,
        purpose: CodexBackendUse,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        assert_eq!(purpose, CodexBackendUse::Observe, "a lookup starts nothing");
        Box::pin(std::future::ready(Err(CodexBackendRefusal::NotRunning)))
    }
    fn running_account(&self, _: uuid::Uuid) -> Result<NativeControlBackend, CodexBackendRefusal> {
        Err(CodexBackendRefusal::NotRunning)
    }
    fn catalogues(&self) -> BoxFuture<'_, std::io::Result<Vec<CodexCatalogue>>> {
        let folder = |home: &Path, account| CodexCatalogue {
            codex_home: home.to_owned(),
            account,
            label: None,
        };
        Box::pin(std::future::ready(Ok(vec![
            folder(&self.shared.codex_home, None),
            folder(self.account.path(), Some(uuid::Uuid::now_v7())),
        ])))
    }
}

async fn store_thread(home: &Path, id: &str) {
    let options = SqliteConnectOptions::new()
        .filename(home.join("state_5.sqlite"))
        .create_if_missing(true);
    let mut catalogue = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql("CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER)")
        .execute(&mut catalogue)
        .await
        .unwrap();
    sqlx::query("INSERT INTO threads VALUES (?, 0)")
        .bind(id)
        .execute(&mut catalogue)
        .await
        .unwrap();
    catalogue.close().await.unwrap();
}

/// A message to a session of an account whose server is stopped finds its recipient in the
/// account's folder. A folder that cannot be read leaves an unknown id open, never absent.
#[tokio::test]
async fn a_session_of_a_stopped_account_is_found_in_its_folder() {
    let home = tempfile::tempdir().unwrap();
    let [owned, managed, unknown] = [1, 2, 3].map(|number| {
        format!("019f0000-0000-7000-8000-{number:012}")
            .parse::<SessionId>()
            .unwrap()
    });
    let account = tempfile::tempdir().unwrap();
    let broken = account.path().join("state_5.sqlite");
    store_thread(home.path(), owned.as_str()).await;
    store_thread(account.path(), managed.as_str()).await;
    let servers: Arc<dyn CodexBackendDirectory> = Arc::new(StoppedAccount {
        shared: NativeControlBackend::shared_for_test(home.path(), NativeGenerationGate::default()),
        account,
    });
    let inventory =
        CodexSessionInventory::new(servers, Arc::new(UnmaterializedThreadHolder::new()));
    for (id, expected) in [(&owned, 1), (&managed, 1), (&unknown, 0)] {
        let answer = inventory.lookup_session(id).await;
        assert_eq!(answer, SessionInventoryAnswer::Complete(expected));
    }
    std::fs::write(broken, "not a database").unwrap();
    let answer = inventory.lookup_session(&owned).await;
    assert_eq!(answer, SessionInventoryAnswer::Complete(1));
    let answer = inventory.lookup_session(&unknown).await;
    assert_eq!(answer, SessionInventoryAnswer::AtLeast(0));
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
        if event.metadata().target() != "codex_router_host::recipient_inventory_readability" {
            return;
        }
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
        NativeControlBackend::shared_for_test(home.path(), NativeGenerationGate::default()),
        Arc::new(UnmaterializedThreadHolder::new()),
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

#[tokio::test]
async fn hung_codex_app_server_timed_out_by_directory_logs_no_answer_in_time_once_and_recovers() {
    use codex_native_integration::{NativePayloadSchemas, NativeSchemaBundle};
    use futures_util::{SinkExt as _, StreamExt as _};
    use router_clock::{ManualClock, RuntimeClock as _};
    use serde_json::{Value, json};
    use std::time::Duration;
    use switchboard_message_custody::recipient_sessions::{
        CombinedRecipientSessionDirectory, InventoryRead, RecipientSessionAnswer,
        RecipientSessionDirectory as _, RecipientSessionSources,
    };
    use tokio::net::UnixListener;
    use tokio_tungstenite::tungstenite::Message;
    use tracing_subscriber::layer::SubscriberExt;

    struct EmptyInventory;
    impl SessionInventory for EmptyInventory {
        fn lookup_session<'lookup>(&'lookup self, _: &'lookup SessionId) -> InventoryRead<'lookup> {
            Box::pin(std::future::ready(SessionInventoryAnswer::Complete(0)))
        }
    }

    let root = tempfile::tempdir().unwrap();
    let socket_path = root.path().join("native.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();
    let mut definitions = serde_json::Map::new();
    for name in [
        "ThreadRead",
        "ThreadFork",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "TurnInterrupt",
        "TurnStart",
        "TurnSteer",
    ] {
        definitions.insert(format!("{name}Params"), json!({"type": "object"}));
        definitions.insert(format!("{name}Response"), json!({"type": "object"}));
    }
    let bundle = NativeSchemaBundle::from_documents(std::collections::BTreeMap::from([(
        "codex_app_server_protocol.schemas.json".to_owned(),
        json!({"definitions": {"v2": definitions}})
            .to_string()
            .into_bytes(),
    )]))
    .unwrap();
    let schemas = Arc::new(NativePayloadSchemas::from_bundle(&bundle).unwrap());
    let gate = NativeGenerationGate::default();
    gate.activate(
        serde_json::from_value(json!({
            "serviceEpoch": "019f0000-0000-7000-8000-000000000099",
            "generation": 1
        }))
        .unwrap(),
        socket_path,
        Some(schemas),
    )
    .unwrap();

    let captured = CapturedEvents::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(captured.clone()));

    let inventory = Arc::new(CodexSessionInventory::new(
        NativeControlBackend::shared_for_test(root.path(), gate),
        Arc::new(UnmaterializedThreadHolder::new()),
    ));
    let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
        codex: inventory,
        managed_providers: Arc::new(EmptyInventory),
        claude_terminal: Arc::new(EmptyInventory),
        antigravity_cli: Arc::new(EmptyInventory),
    });
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let target: SessionId = "019f0000-0000-7000-8000-00000000c0de".parse().unwrap();

    // Attempt 1: caller drops before deadline (no warning).
    // Attempts 2 & 3: directory times out (1 WARN "no_answer_in_time").
    // Attempt 4: Codex answers cleanly (1 INFO "readable again").
    let (list_seen_tx, mut list_seen_rx) = tokio::sync::watch::channel(0usize);
    let server = tokio::spawn(async move {
        for attempt in 1..=4usize {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let req: Value = serde_json::from_str(&text).unwrap();
                let Some(id) = req.get("id").cloned() else {
                    continue;
                };
                if req["method"] == "initialize" {
                    ws.send(Message::Text(
                        json!({"id": id, "result": {}}).to_string().into(),
                    ))
                    .await
                    .unwrap();
                } else if req["method"] == "thread/loaded/list" {
                    let _ = list_seen_tx.send(attempt);
                    if attempt <= 3 {
                        let _ = ws.next().await;
                    } else {
                        ws.send(Message::Text(
                            json!({"id": id, "result": {"data": [], "nextCursor": null}})
                                .to_string()
                                .into(),
                        ))
                        .await
                        .unwrap();
                    }
                    break;
                }
            }
        }
    });

    // Attempt 1: caller drops the lookup before the deadline -> zero log lines.
    {
        let deadline = clock.monotonic_now().after(Duration::from_secs(5));
        let mut lookup = directory.query_until(&target, clock.as_ref(), deadline);
        tokio::select! {
            biased;
            _ = &mut lookup => panic!("attempt 1 should still be pending"),
            _ = list_seen_rx.wait_for(|&seen| seen >= 1) => {}
        }
        drop(lookup);
    }
    assert!(
        captured.0.lock().unwrap().is_empty(),
        "dropping a caller before deadline must emit no warning: {:?}",
        captured.0.lock().unwrap()
    );

    // Attempts 2 & 3: directory hits its deadline -> exactly one WARN ("no_answer_in_time").
    for attempt in 2..=3usize {
        let deadline = clock.monotonic_now().after(Duration::from_secs(5));
        let mut lookup = directory.query_until(&target, clock.as_ref(), deadline);
        let clock_ref = clock.clone();
        let (answer, ()) = tokio::join!(&mut lookup, async {
            list_seen_rx
                .wait_for(|&seen| seen >= attempt)
                .await
                .unwrap();
            clock_ref.advance(Duration::from_secs(5)).unwrap();
        });
        assert_eq!(answer, RecipientSessionAnswer::CouldNotTell);
    }

    let after_hangs = captured.0.lock().unwrap().clone();
    assert_eq!(after_hangs.len(), 1, "{after_hangs:?}");
    assert_eq!(after_hangs[0].0, tracing::Level::WARN);
    assert!(
        after_hangs[0].1.contains("program=\"codex_app_server\""),
        "{}",
        after_hangs[0].1
    );
    assert!(
        after_hangs[0].1.contains("failure=\"no_answer_in_time\""),
        "{}",
        after_hangs[0].1
    );

    // Attempt 4: answers cleanly -> UnknownSession and one INFO recovery.
    let deadline = clock.monotonic_now().after(Duration::from_secs(5));
    assert_eq!(
        directory
            .query_until(&target, clock.as_ref(), deadline)
            .await,
        RecipientSessionAnswer::UnknownSession
    );
    server.await.unwrap();

    let events = captured.0.lock().unwrap().clone();
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[1].0, tracing::Level::INFO);
    assert!(
        events[1].1.contains("program=\"codex_app_server\""),
        "{}",
        events[1].1
    );
    assert!(
        events[1]
            .1
            .contains("previous_failure=\"no_answer_in_time\""),
        "{}",
        events[1].1
    );
}
