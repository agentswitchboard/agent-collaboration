use crate::{
    BodyBlobInput, BodyBlobRead, SavedSessionLogEvent, SessionLogEventPayload,
    SessionLogGroupMember, SessionLogHistoryId, SessionLogKey, SessionLogMemberOutcome,
    SessionLogSessionInput, SessionLogStore, SessionLogTrouble,
    session_log_test_support::{AT_MS, assistant_message, event, opened_store, store_with_session},
};
use sqlx::{Connection, SqliteConnection};

#[tokio::test]
async fn session_log_writer_uses_sqlite_with_the_wal_reset_fix() {
    let (_root, mut store) = opened_store().await;
    let version: String = sqlx::query_scalar("SELECT sqlite_version()")
        .fetch_one(store.connection.get().await.expect("writer connection"))
        .await
        .expect("SQLite version");

    let components: [u32; 3] = version
        .split('.')
        .map(|part| part.parse().expect("numeric SQLite version component"))
        .collect::<Vec<_>>()
        .try_into()
        .expect("three SQLite version components");
    eprintln!("session log writer SQLite {version}");
    // SQLite withdrew 3.52.0. It is older than 3.51.3 and may still have the fault.
    assert!(
        components >= [3, 51, 3],
        "SQLite {version} predates the WAL-reset fix"
    );
}

/// UW-22 removal probe. If SQLx learns about SQLite's automatic rollback,
/// this pin should fail and the store's reconnect can be reconsidered.
#[tokio::test]
async fn sqlx_depth_survives_sqlite_automatic_rollback_on_full() {
    let mut connection = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE sample (payload BLOB)")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("PRAGMA max_page_count = 2")
        .execute(&mut connection)
        .await
        .unwrap();
    let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let error = sqlx::query("INSERT INTO sample VALUES (zeroblob(131072))")
        .execute(&mut *transaction)
        .await
        .unwrap_err();
    assert_eq!(
        error.as_database_error().unwrap().code().as_deref(),
        Some("13")
    );
    drop(transaction);
    connection.ping().await.unwrap();
    assert!(
        connection.is_in_transaction(),
        "SQLx fixed UW-22, check whether the workaround can be removed"
    );
    assert!(matches!(
        connection.begin_with("BEGIN IMMEDIATE").await,
        Err(sqlx::Error::InvalidSavePointStatement)
    ));
    // SQLite itself has no transaction, so the very same SQL succeeds.
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query("ROLLBACK")
        .execute(&mut connection)
        .await
        .unwrap();
}

#[tokio::test]
async fn full_log_keeps_the_same_history_and_durability_across_retries() {
    let (_root, mut store, key) = store_with_session("retry").await;
    let before = store.head(&key).await.unwrap().unwrap();
    let policy = store.durability().await.unwrap();
    let record = event(
        &store,
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("full", 1, &"text ".repeat(24_000)),
        },
    );
    let group = [SessionLogGroupMember::Events {
        session_key: key.clone(),
        events: vec![record.clone()],
    }];
    store.cap_file_pages(1).await.unwrap();
    for _ in 0..2 {
        let failure = store.commit_group(&group, AT_MS).await.unwrap_err();
        assert_eq!(failure.store_error().trouble(), SessionLogTrouble::Full);
        assert_eq!(store.head(&key).await.unwrap().unwrap(), before);
        assert_eq!(store.durability().await.unwrap(), policy);
    }
    store.cap_file_pages(u32::MAX).await.unwrap();
    store.commit_group(&group, AT_MS).await.unwrap();
    let saved = store.events_after(&before.history_id, 0, 2).await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].event_id, record.event_id);
    assert_eq!(saved[0].record.payload, record.payload);
}

async fn assert_group_and_probe_recover(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    history: &SessionLogHistoryId,
) {
    store.cap_file_pages(u32::MAX).await.unwrap();
    let record = event(
        store,
        SessionLogEventPayload::TurnStarted {
            turn_id: "after-full".parse().unwrap(),
        },
    );
    let group = [SessionLogGroupMember::Events {
        session_key: key.clone(),
        events: vec![record.clone()],
    }];
    let outcome = store
        .commit_group(&group, AT_MS)
        .await
        .expect("first save after freeing space");
    assert_eq!(
        outcome,
        [SessionLogMemberOutcome::EventsSaved {
            history_id: history.clone(),
            events: vec![SavedSessionLogEvent {
                event_id: record.event_id.clone(),
                event_number: 1,
            }],
        }]
    );
    store
        .probe_writable()
        .await
        .expect("writer can take the lock");
    let saved = store.events_after(history, 0, 2).await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].event_id, record.event_id);
    assert_eq!(saved[0].record.payload, record.payload);
}

#[tokio::test]
async fn full_during_body_write_allows_the_next_group_probe_and_same_body() {
    let (_root, mut store, key) = store_with_session("body-full").await;
    let history = store.head(&key).await.unwrap().unwrap().history_id;
    let input = BodyBlobInput {
        blob_id: store.ids().mint_text(AT_MS).parse().unwrap(),
        session_key: key.clone(),
        request_id: store.ids().mint_text(AT_MS),
        sha256_hex: "b".repeat(64).parse().unwrap(),
        media_type: "text/plain".into(),
        name: "paste.txt".into(),
        is_text: true,
        body: vec![b'x'; 128 * 1024],
    };
    store.cap_file_pages(1).await.unwrap();
    let failure = store.write_body_blob(&input, AT_MS).await.unwrap_err();
    assert_eq!(failure.trouble(), SessionLogTrouble::Full);

    assert_group_and_probe_recover(&mut store, &key, &history).await;
    assert!(store.write_body_blob(&input, AT_MS).await.unwrap());
    assert_eq!(
        store
            .read_body_blob(&key, &input.blob_id, 0, None)
            .await
            .unwrap(),
        BodyBlobRead::Bytes {
            total_bytes: u64::try_from(input.body.len()).unwrap(),
            bytes: input.body,
        }
    );
}

#[tokio::test]
async fn full_during_history_replacement_allows_the_next_group_probe_and_replacement() {
    let (_root, mut store, key) = store_with_session("history-full").await;
    let mut history = store.head(&key).await.unwrap().unwrap().history_id;
    store.cap_file_pages(1).await.unwrap();
    // Replacements retain the old rows. Fill the existing page until the next row needs another.
    for _ in 0..1024 {
        match store.replace_history(&key, false, AT_MS).await {
            Ok(next) => history = next,
            Err(failure) => {
                assert_eq!(failure.trouble(), SessionLogTrouble::Full);
                assert_group_and_probe_recover(&mut store, &key, &history).await;
                let next = store.replace_history(&key, false, AT_MS).await.unwrap();
                assert_ne!(next, history);
                assert_eq!(store.head(&key).await.unwrap().unwrap().history_id, next);
                return;
            }
        }
    }
    panic!("history replacement never hit the file cap");
}

#[tokio::test]
async fn full_during_session_creation_allows_the_next_group_probe_and_creation() {
    let (_root, mut store, key) = store_with_session("existing").await;
    let history = store.head(&key).await.unwrap().unwrap().history_id;
    store.cap_file_pages(1).await.unwrap();
    for index in 0..1024 {
        let input = SessionLogSessionInput {
            session_key: SessionLogKey::new(format!("new-{index}")),
            agent_kind: None,
            agent_session_id: None,
        };
        if let Err(failure) = store.ensure_session(&input, AT_MS).await {
            assert_eq!(failure.trouble(), SessionLogTrouble::Full);
            assert_group_and_probe_recover(&mut store, &key, &history).await;
            assert_eq!(store.head(&input.session_key).await.unwrap(), None);
            let created = store.ensure_session(&input, AT_MS).await.unwrap();
            assert_eq!(store.head(&input.session_key).await.unwrap(), Some(created));
            return;
        }
    }
    panic!("session creation never hit the file cap");
}
