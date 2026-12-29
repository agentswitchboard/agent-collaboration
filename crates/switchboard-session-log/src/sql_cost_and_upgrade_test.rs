//! SQL work per lookup on an upgraded history. Keep the result sizes fixed as history grows.
use super::{OPEN_WAITS_AT_SQL, SessionLogReader};
use crate::{
    OpenApprovalWaitRow, SESSION_LOG_FILE_NAME, SessionLogEventPayload as Payload,
    SessionLogHistoryId, SessionLogKey, SessionLogSessionInput, SessionLogStore, TurnEndOutcome,
    WaitCloseState,
    session_log_store::ITEM_AGENT_MESSAGE_ID_SQL,
    session_log_test_support::{AT_MS, assistant_message, event, save_commands},
    store_refill::INTERRUPTED_TURNS_SQL,
};
use sqlx::{Connection, Row, SqliteConnection};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn count_steps(db: &mut SqliteConnection) -> Arc<AtomicUsize> {
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    db.lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    steps
}

fn check_costs<const N: usize>(names: [&str; N], small: [usize; N], large: [usize; N]) {
    for ((name, before), after) in names.into_iter().zip(small).zip(large) {
        eprintln!("{name} VM steps 100={before}, 5000={after}");
        assert!(
            before > 0 && after > 0 && after < 2 * before,
            "{name}: {before} -> {after}"
        );
    }
}

fn check_searches(rows: &[sqlx::sqlite::SqliteRow], searches: &[(&str, &str)]) {
    let plan: Vec<_> = rows
        .iter()
        .map(|row| row.get::<&str, _>("detail"))
        .collect();
    eprintln!("{plan:?}");
    assert!(
        plan.iter().all(|line| !line.starts_with("SCAN ")),
        "{plan:?}"
    );
    for &(table, index) in searches {
        assert!(
            plan.iter()
                .any(|line| line.starts_with(&format!("SEARCH {table} ")) && line.contains(index)),
            "missing {table} {index}: {plan:?}"
        );
    }
}

async fn measure_refill(size: u64) -> [usize; 7] {
    let (_folder, mut store, key) =
        crate::session_log_test_support::store_with_session("refill-cost").await;
    let history = store.head(&key).await.unwrap().unwrap().history_id;
    let mut events = Vec::new();
    for place in 1..=size {
        let turn_id: switchboard_session_payloads::TurnId =
            format!("turn-{place}").parse().unwrap();
        events.push(event(
            &store,
            Payload::TurnStarted {
                turn_id: turn_id.clone(),
            },
        ));
        let mut item = assistant_message(&format!("item-{place}"), place, "saved");
        item.turn = Some(turn_id.clone());
        let mut finished = event(&store, Payload::ItemFinished { item });
        finished.context.agent_message_id = Some(format!("message-{place}"));
        events.push(finished);
        events.push(event(
            &store,
            Payload::TurnEnded {
                turn_id,
                outcome: TurnEndOutcome::Ended,
            },
        ));
    }
    let turn: switchboard_session_payloads::TurnId = "interrupted".parse().unwrap();
    events.push(event(
        &store,
        Payload::TurnStarted {
            turn_id: turn.clone(),
        },
    ));
    events.push(event(
        &store,
        Payload::TurnInterrupted {
            turn_id: turn.clone(),
        },
    ));
    let interrupted_by = events.last().unwrap().event_id.clone();
    save_commands(&mut store, &key, events).await;
    let refill = event(
        &store,
        Payload::Refilled {
            from_turn_id: turn.clone(),
            refilled_items: 1,
        },
    );
    let hit: switchboard_session_payloads::ItemId = format!("item-{size}").parse().unwrap();
    let db = store.connection.get().await.unwrap();
    let explain = |sql: &str| sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")));
    let id = history.as_str();
    let interrupted = explain(INTERRUPTED_TURNS_SQL)
        .bind(id)
        .bind(10_i64)
        .fetch_all(&mut *db)
        .await
        .unwrap();
    check_searches(
        &interrupted,
        &[("t", "session_turns_interrupted"), ("e", "event_id=?")],
    );
    let update = explain(include_str!("refilled_turns.sql"))
        .bind(refill.event_id.as_str())
        .bind(AT_MS)
        .bind(id)
        .bind(id)
        .bind(turn.as_str())
        .fetch_all(&mut *db)
        .await
        .unwrap();
    check_searches(
        &update,
        &[
            ("session_turns", "session_turns_interrupted"),
            ("e", "event_id=?"),
            ("t2", "turn_id=?"),
            ("e2", "event_id=?"),
        ],
    );
    let view = explain(include_str!("bounded_view.sql"))
        .bind(id)
        .bind(10_i64)
        .fetch_all(&mut *db)
        .await
        .unwrap();
    check_searches(
        &view,
        &[
            ("items", "session_items_by_place"),
            ("events", "event_id=?"),
        ],
    );
    let message = explain(ITEM_AGENT_MESSAGE_ID_SQL)
        .bind(key.as_str())
        .bind(hit.as_str())
        .fetch_all(&mut *db)
        .await
        .unwrap();
    check_searches(
        &message,
        &[
            ("h", "session_key=?"),
            ("s", "history_id=?"),
            ("i", "item_id=?"),
        ],
    );

    let steps = count_steps(db).await;
    let measured = || steps.swap(0, Ordering::Relaxed);
    let turns: Vec<String> = sqlx::query_scalar(INTERRUPTED_TURNS_SQL)
        .bind(id)
        .bind(10_i64)
        .fetch_all(&mut *db)
        .await
        .unwrap();
    let select = measured();
    assert_eq!(turns, ["interrupted"]);
    // Isolate the UPDATE using an existing FK, then restore the row for the real commit.
    let mut probe = db.begin().await.unwrap();
    measured();
    let result = sqlx::query(include_str!("refilled_turns.sql"))
        .bind(interrupted_by.as_str())
        .bind(AT_MS)
        .bind(id)
        .bind(id)
        .bind(turn.as_str())
        .execute(&mut *probe)
        .await
        .unwrap();
    let update_steps = measured();
    assert_eq!(result.rows_affected(), 1);
    probe.rollback().await.unwrap();
    measured();
    let page = store.bounded_view(&history, 10).await.unwrap();
    let bounded = measured();
    assert_eq!(
        page.iter().map(|row| row.place).collect::<Vec<_>>(),
        (1..=10).collect::<Vec<_>>()
    );
    let found = store.item_agent_message_id(&key, &hit).await.unwrap();
    let lookup = measured();
    assert_eq!(found, Some(format!("message-{size}")));
    let absent = store
        .item_agent_message_id(&key, &"missing".parse().unwrap())
        .await
        .unwrap();
    let miss = measured();
    assert_eq!(absent, None);
    let replay = vec![assistant_message("first", 1, "saved")];
    assert!(
        store
            .refill_or_backfill(&key, replay)
            .await
            .unwrap()
            .is_empty()
    );
    let plan = measured();
    let closed_by = refill.event_id.clone();
    save_commands(&mut store, &key, vec![refill]).await;
    let commit = measured();
    let db = store.connection.get().await.unwrap();
    db.lock_handle().await.unwrap().remove_progress_handler();
    let ended: Vec<String> = sqlx::query_scalar(
        "SELECT turn_id FROM session_turns WHERE history_id=? AND turn_state='ended' AND closed_event_id=?",
    ).bind(id).bind(closed_by.as_str()).fetch_all(db).await.unwrap();
    assert_eq!(ended, ["interrupted"]);
    [select, update_steps, bounded, lookup, miss, plan, commit]
}

#[tokio::test]
async fn refill_and_item_queries_do_not_walk_ended_turns_or_older_items() {
    check_costs(
        [
            "interrupted",
            "refilled update",
            "bounded view",
            "item hit",
            "item miss",
            "short replay",
            "refilled commit",
        ],
        measure_refill(100).await,
        measure_refill(5000).await,
    );
}

async fn seed_waits(
    path: &std::path::Path,
    key: &SessionLogKey,
    count: i64,
) -> SessionLogHistoryId {
    let previous = sqlx::migrate::Migrator::with_migrations(
        crate::schema::MIGRATOR
            .iter()
            .filter(|m| m.version <= 20261226000004)
            .cloned()
            .collect(),
    );
    let mut store = SessionLogStore::open_with_migrator(path, &previous)
        .await
        .unwrap();
    let history = store
        .ensure_session(
            &SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: None,
            },
            AT_MS,
        )
        .await
        .unwrap()
        .history_id;
    let db = store.connection.get().await.unwrap();
    // Each pair opens then closes a wait. The last opening has no closing event yet.
    let tip = 2 * count + 1;
    let events = sqlx::query(
        "WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n < ?)
         INSERT INTO session_events(event_id, history_id, event_number, format_version, encoding,
             request_id, event_kind, body, created_at, updated_at)
         SELECT printf('019f0000-0000-7000-8000-%012x',n), ?, n, 1, 'plainJson', '',
             CASE n%2 WHEN 1 THEN 'approvalWaitOpened' ELSE 'approvalWaitClosed' END,
             CASE n%2 WHEN 1 THEN json_object('kind','approvalWaitOpened','privateRef','wait-'||n)
               ELSE json_object('kind','approvalWaitClosed','privateRef','wait-'||(n-1),'localState','closed') END,
             1, 1 FROM numbers",
    ).bind(tip).bind(history.as_str()).execute(&mut *db).await.unwrap();
    assert_eq!(events.rows_affected(), u64::try_from(tip).unwrap());
    let waits = sqlx::query(
        "INSERT INTO approval_waits(wait_row_id,private_ref,history_id,router_run_id,local_state,
             opened_event_id,closed_event_id,created_at,updated_at)
         SELECT printf('019f0000-0000-7000-8000-%012x',100000+event_number),
             'wait-'||event_number,history_id,'019f0000-0000-7000-8000-000000099999',
             CASE WHEN event_number=?1 THEN 'open' ELSE 'closed' END, event_id,
             CASE WHEN event_number<?1 THEN printf('019f0000-0000-7000-8000-%012x',event_number+1) END,
             1,1 FROM session_events WHERE history_id=?2 AND event_number%2=1",
    ).bind(tip).bind(history.as_str()).execute(&mut *db).await.unwrap();
    assert_eq!(waits.rows_affected(), u64::try_from(count + 1).unwrap());
    sqlx::query("UPDATE session_histories SET newest_event_number=? WHERE history_id=?")
        .bind(tip)
        .bind(history.as_str())
        .execute(db)
        .await
        .unwrap();
    store.close_writer().await.unwrap();
    history
}

async fn measure_waits(count: i64) -> [usize; 4] {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(SESSION_LOG_FILE_NAME);
    let key = SessionLogKey::new("wait-cost");
    let history = seed_waits(&path, &key, count).await;
    let mut store = SessionLogStore::open(&path).await.unwrap();
    let db = store.connection.get().await.unwrap();
    let tip = 2 * count + 1;
    let rows: Vec<(String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT private_ref, opened_event_number, closed_event_number FROM approval_waits ORDER BY opened_event_number",
    ).fetch_all(db).await.unwrap();
    assert_eq!(rows.len(), usize::try_from(count + 1).unwrap());
    for ((name, opened, closed), number) in rows.into_iter().zip((1..=tip).step_by(2)) {
        assert_eq!(name, format!("wait-{number}"));
        assert_eq!(opened, number);
        assert_eq!(closed, (number < tip).then_some(number + 1));
    }
    let reader = SessionLogReader::open(&store).await.unwrap();
    let mut held = Vec::new();
    for _ in 0..3 {
        held.push(reader.acquire().await.unwrap());
    }
    let mut db = reader.acquire().await.unwrap();
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {OPEN_WAITS_AT_SQL}"
    )))
    .bind(history.as_str())
    .bind(tip)
    .fetch_all(&mut *db)
    .await
    .unwrap();
    check_searches(
        &plan,
        &[
            ("approval_waits", "approval_waits_still_open"),
            ("approval_waits", "approval_waits_closed_after"),
        ],
    );
    let steps = count_steps(&mut db).await;
    drop(db);
    let measured = || steps.swap(0, Ordering::Relaxed);
    let tip = u64::try_from(tip).unwrap();
    let expected = |number| OpenApprovalWaitRow {
        private_ref: format!("wait-{number}"),
        opened_at: number,
        turn_id: None,
    };
    let current = reader.open_waits_at(&history, tip).await.unwrap();
    let live = measured();
    assert_eq!(current, [expected(tip)]);
    let past = reader.open_waits_at(&history, tip - 2).await.unwrap();
    let historical = measured();
    assert_eq!(past, [expected(tip - 2)]);
    let close = event(
        &store,
        Payload::ApprovalWaitClosed {
            private_ref: format!("wait-{tip}"),
            turn_id: None,
            item_id: None,
            local_state: WaitCloseState::Closed,
        },
    );
    save_commands(&mut store, &key, vec![close]).await;
    let empty = reader.open_waits_at(&history, tip + 1).await.unwrap();
    let closed = measured();
    assert!(empty.is_empty());
    let pinned = reader.open_waits_at(&history, tip).await.unwrap();
    let prior = measured();
    assert_eq!(pinned, [expected(tip)]);
    reader
        .acquire()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    drop(held);
    let mut open = event(
        &store,
        Payload::ApprovalWaitOpened {
            private_ref: "new".into(),
            turn_id: None,
            item_id: None,
        },
    );
    open.context.router_run_id = Some("019f0000-0000-7000-8000-000000099999".into());
    save_commands(&mut store, &key, vec![open]).await;
    assert!(
        reader
            .open_waits_at(&history, tip + 1)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        reader.open_waits_at(&history, tip + 2).await.unwrap(),
        [OpenApprovalWaitRow {
            private_ref: "new".into(),
            opened_at: tip + 2,
            turn_id: None,
        }]
    );
    reader.close().await;
    store.close_writer().await.unwrap();
    [live, historical, closed, prior]
}

#[tokio::test]
async fn upgraded_waits_seek_open_and_recently_closed_ranges_at_each_pin() {
    check_costs(
        ["live", "historical", "empty tip", "before close"],
        measure_waits(100).await,
        measure_waits(5000).await,
    );
}
