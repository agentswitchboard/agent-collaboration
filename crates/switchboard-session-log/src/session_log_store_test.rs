use crate::{
    SessionLogKey, SessionLogSessionInput, SessionRegistrationBinding,
    session_log_test_support::{AT_MS, opened_store},
};

fn registration() -> (SessionLogSessionInput, SessionRegistrationBinding) {
    let input = SessionLogSessionInput {
        session_key: SessionLogKey::new("empty-chat"),
        agent_kind: Some("claude-local".into()),
        agent_session_id: Some("empty-chat".into()),
    };
    let binding = SessionRegistrationBinding {
        central_session_id: "019f0000-0000-7000-8000-000000001a01"
            .parse()
            .expect("central"),
        workspace_id: Some(
            "019f0000-0000-7000-8000-000000001a02"
                .parse()
                .expect("workspace"),
        ),
    };
    (input, binding)
}

#[tokio::test]
async fn registered_session_gets_one_empty_history_and_reuses_it_without_writing() {
    let (_folder, mut store) = opened_store().await;
    let (input, binding) = registration();
    let head = store
        .ensure_registered_session(&input, &binding, AT_MS)
        .await
        .expect("register");
    let repeated = store
        .ensure_registered_session(&input, &binding, AT_MS + 1)
        .await
        .expect("repeat");
    assert_eq!(head, repeated);
    assert_eq!(head.workspace_id, binding.workspace_id);
    assert_eq!(head.central_session_id, Some(binding.central_session_id));
    let rows: Vec<(String, String, String, i64, i64, i64)> = sqlx::query_as(
        "SELECT h.session_key, h.agent_kind, h.agent_session_id, h.updated_at, \
         s.newest_event_number, s.next_item_place FROM session_headers h \
         JOIN session_histories s ON h.current_history_id = s.history_id AND h.session_log_id = s.session_log_id"
    ).fetch_all(store.connection.get().await.expect("writer")).await.expect("registration rows");
    assert_eq!(
        rows,
        [(
            "empty-chat".into(),
            "claude-local".into(),
            "empty-chat".into(),
            AT_MS,
            0,
            1
        )]
    );
}

#[tokio::test]
async fn registered_session_binds_an_existing_unbound_history_in_place() {
    let (_folder, mut store) = opened_store().await;
    let (input, binding) = registration();
    let old = store
        .ensure_session(&input, AT_MS)
        .await
        .expect("early event");
    assert_eq!(old.workspace_id, None);
    let head = store
        .ensure_registered_session(&input, &binding, AT_MS + 1)
        .await
        .expect("bind");
    assert_eq!(head.history_id, old.history_id);
    assert_eq!(head.workspace_id, binding.workspace_id);
    assert_eq!(head.central_session_id, Some(binding.central_session_id));
}

#[tokio::test]
async fn registered_session_rolls_back_header_and_history_when_binding_fails() {
    let (_folder, mut store) = opened_store().await;
    let (input, binding) = registration();
    sqlx::query(
        "CREATE TEMP TRIGGER reject_binding BEFORE UPDATE OF workspace_id ON session_headers \
                 BEGIN SELECT RAISE(ABORT, 'binding rejected'); END",
    )
    .execute(store.connection.get().await.expect("writer"))
    .await
    .expect("inject failure");
    assert!(
        store
            .ensure_registered_session(&input, &binding, AT_MS)
            .await
            .is_err()
    );
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM session_headers), (SELECT count(*) FROM session_histories)",
    )
    .fetch_one(store.connection.get().await.expect("writer"))
    .await
    .expect("counts");
    assert_eq!(counts, (0, 0));
}

async fn registration_steps(size: usize) -> [usize; 2] {
    use crate::{session_log_store::HEAD_SQL, session_rows::ensure_session_in};
    use sqlx::{Connection, Row};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let (_folder, mut store) = opened_store().await;
    let (mut input, binding) = registration();
    let db = store.connection.get().await.expect("connection");
    let mut seed = db.begin().await.expect("seed");
    for number in 0..size {
        input.session_key = SessionLogKey::new(format!("prior-{number}"));
        input.agent_session_id = Some(format!("prior-{number}"));
        ensure_session_in(&mut seed, &store.ids, &input, AT_MS)
            .await
            .expect("seed header");
    }
    seed.commit().await.expect("commit seed");
    let (input, _) = registration();
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {HEAD_SQL}"
    )))
    .bind(input.session_key.as_str())
    .fetch_all(&mut *db)
    .await
    .expect("plan");
    for row in plan {
        let detail: &str = row.get("detail");
        eprintln!("{detail}");
        assert!(detail.starts_with("SEARCH "), "{detail}");
    }
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    db.lock_handle()
        .await
        .expect("handle")
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let created = store
        .ensure_registered_session(&input, &binding, AT_MS)
        .await
        .expect("insert");
    let insert = steps.swap(0, Ordering::Relaxed);
    let existing = store
        .ensure_registered_session(&input, &binding, AT_MS + 1)
        .await
        .expect("read");
    let hit = steps.load(Ordering::Relaxed);
    store
        .connection
        .get()
        .await
        .expect("writer")
        .lock_handle()
        .await
        .expect("handle")
        .remove_progress_handler();
    assert_eq!(created, existing);
    [insert, hit]
}

#[tokio::test]
async fn registered_session_cost_is_bounded_per_target() {
    let small = registration_steps(100).await;
    let large = registration_steps(5_000).await;
    eprintln!("registration VM steps [insert, hit] 100={small:?}, 5000={large:?}");
    for (before, after) in small.into_iter().zip(large) {
        assert!(before > 0 && after > 0 && after < 2 * before);
    }
}
