use super::{
    SessionLogReader, TURN_ASSISTANT_REPLY_TEXT, TURN_END_OUTCOME, TURN_FOR_INPUT, TurnId,
};
use crate::{
    SESSION_LOG_FILE_NAME, SessionLogEventPayload as Payload, SessionLogHistoryId, SessionLogKey,
    SessionLogSessionInput, SessionLogStore, TurnEndOutcome,
    session_log_test_support::{
        AT_MS, assistant_message, event, save_commands, store_with_session,
    },
};
use sqlx::Row as _;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn seed_before_indexes(
    path: &std::path::Path,
    key: &SessionLogKey,
    size: u64,
) -> SessionLogHistoryId {
    let previous = sqlx::migrate::Migrator::with_migrations(
        crate::schema::MIGRATOR
            .iter()
            .filter(|migration| migration.version <= 20261226000004)
            .cloned()
            .collect(),
    );
    let mut store = SessionLogStore::open_with_migrator(path, &previous)
        .await
        .unwrap();
    let head = store
        .ensure_session(
            &SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: None,
            },
            AT_MS,
        )
        .await
        .unwrap();
    let mut events = Vec::new();
    for place in 1..=size {
        let turn_id: TurnId = format!("turn-{place}").parse().unwrap();
        let mut started = event(
            &store,
            Payload::TurnStarted {
                turn_id: turn_id.clone(),
            },
        );
        started.context.agent_turn_id = Some(format!("input-{place}"));
        let mut item =
            assistant_message(&format!("item-{place}"), place, &format!("reply-{place}"));
        item.turn = Some(turn_id.clone());
        events.push(started);
        events.push(event(&store, Payload::ItemFinished { item }));
        events.push(event(
            &store,
            Payload::TurnEnded {
                turn_id,
                outcome: TurnEndOutcome::Ended,
            },
        ));
    }
    save_commands(&mut store, key, events).await;
    store.close().await.unwrap();
    head.history_id
}

#[tokio::test]
async fn turn_end_outcome_requires_a_matching_end_event() {
    let (_folder, mut store, key) = store_with_session("turn-outcome").await;
    let [ended, lost, interrupted, open, missing] =
        ["ended", "lost", "interrupted", "open", "missing"].map(|id| id.parse::<TurnId>().unwrap());
    let mut events = Vec::new();
    for (turn, outcome) in [
        (&ended, TurnEndOutcome::Ended),
        (&lost, TurnEndOutcome::Lost),
    ] {
        events.push(event(
            &store,
            Payload::TurnStarted {
                turn_id: turn.clone(),
            },
        ));
        events.push(event(
            &store,
            Payload::TurnEnded {
                turn_id: turn.clone(),
                outcome,
            },
        ));
    }
    events.push(event(
        &store,
        Payload::TurnStarted {
            turn_id: interrupted.clone(),
        },
    ));
    events.push(event(
        &store,
        Payload::TurnInterrupted {
            turn_id: interrupted.clone(),
        },
    ));
    events.push(event(
        &store,
        Payload::TurnStarted {
            turn_id: open.clone(),
        },
    ));
    save_commands(&mut store, &key, events).await;

    let reader = SessionLogReader::open(&store).await.unwrap();
    for (turn, expected) in [
        (&ended, Some(TurnEndOutcome::Ended)),
        (&lost, Some(TurnEndOutcome::Lost)),
        (&interrupted, None),
        (&open, None),
        (&missing, None),
    ] {
        assert_eq!(reader.turn_end_outcome(&key, turn).await.unwrap(), expected);
    }

    sqlx::query(
        "UPDATE session_turns SET closed_event_id =
            (SELECT closed_event_id FROM session_turns WHERE turn_id = ?) WHERE turn_id = ?",
    )
    .bind(lost.as_str())
    .bind(ended.as_str())
    .execute(store.connection.get().await.unwrap())
    .await
    .unwrap();
    assert!(matches!(
        reader.turn_end_outcome(&key, &ended).await,
        Err(crate::SessionLogStoreError::InvalidRow("turn end event"))
    ));
    reader.close().await;
    store.close().await.unwrap();
}

async fn assert_indexed_plan(
    db: &mut sqlx::SqliteConnection,
    sql: &'static str,
    binds: &[&str],
    index: &str,
) {
    let mut query = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")));
    for value in binds {
        query = query.bind(*value);
    }
    let rows = query.fetch_all(db).await.unwrap();
    let plan: Vec<_> = rows
        .iter()
        .map(|row| row.get::<&str, _>("detail"))
        .collect();
    eprintln!("{index}: {plan:?}");
    assert!(
        plan.iter()
            .any(|line| line.starts_with("SEARCH ") && line.contains(index)),
        "{plan:?}"
    );
    assert!(
        !plan
            .iter()
            .any(|line| line.contains("USE TEMP B-TREE") || line.starts_with("SCAN ")),
        "{plan:?}"
    );
}

#[tokio::test]
async fn upgraded_turn_and_reply_lookups_do_fixed_work_for_late_hits_and_misses() {
    let key = SessionLogKey::new("reply-cost");
    let mut costs = Vec::new();
    for size in [100, 5000] {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(SESSION_LOG_FILE_NAME);
        let history = seed_before_indexes(&path, &key, size).await;
        let store = SessionLogStore::open(&path).await.unwrap();
        let reader = SessionLogReader::open(&store).await.unwrap();
        let input = format!("input-{size}");
        let turn: TurnId = format!("turn-{size}").parse().unwrap();
        let missing: TurnId = "turn-missing".parse().unwrap();

        // Hold the other readers so all lookups use the instrumented SQLite worker.
        let mut held = Vec::new();
        for _ in 0..3 {
            held.push(reader.acquire().await.unwrap());
        }
        let mut connection = reader.acquire().await.unwrap();
        assert_indexed_plan(
            &mut connection,
            TURN_FOR_INPUT,
            &[key.as_str(), &input],
            "session_turns_by_agent_turn",
        )
        .await;
        assert_indexed_plan(
            &mut connection,
            TURN_ASSISTANT_REPLY_TEXT,
            &[key.as_str(), history.as_str(), turn.as_str()],
            "session_items_by_turn",
        )
        .await;
        for id in [&turn, &missing] {
            assert_indexed_plan(
                &mut connection,
                TURN_END_OUTCOME,
                &[id.as_str(), key.as_str()],
                "history_id=? AND turn_id=?",
            )
            .await;
        }
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = steps.clone();
        connection
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        drop(connection);

        let found = reader.turn_for_input(&key, &input).await.unwrap();
        let input_hit = steps.swap(0, Ordering::Relaxed);
        let absent = reader.turn_for_input(&key, "input-missing").await.unwrap();
        let input_miss = steps.swap(0, Ordering::Relaxed);
        let reply = reader
            .turn_assistant_reply_text(&key, &history, &turn)
            .await
            .unwrap();
        let reply_hit = steps.swap(0, Ordering::Relaxed);
        let no_reply = reader
            .turn_assistant_reply_text(&key, &history, &missing)
            .await
            .unwrap();
        let reply_miss = steps.swap(0, Ordering::Relaxed);
        let outcome = reader.turn_end_outcome(&key, &turn).await.unwrap();
        let end_hit = steps.swap(0, Ordering::Relaxed);
        let unknown = reader.turn_end_outcome(&key, &missing).await.unwrap();
        let end_miss = steps.swap(0, Ordering::Relaxed);
        reader
            .acquire()
            .await
            .unwrap()
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        drop(held);
        reader.close().await;
        store.close().await.unwrap();

        assert_eq!(found, Some((history, turn)));
        assert_eq!(absent, None);
        assert_eq!(reply, Some(format!("reply-{size}")));
        assert_eq!(no_reply, None);
        assert_eq!(outcome, Some(TurnEndOutcome::Ended));
        assert_eq!(unknown, None);
        costs.push([
            input_hit, input_miss, reply_hit, reply_miss, end_hit, end_miss,
        ]);
    }
    eprintln!("100/5000 VM steps [input hit, miss, reply hit, miss, end hit, miss]: {costs:?}");
    assert_eq!(
        &costs[0][4..],
        &costs[1][4..],
        "turn end lookups must scale at 1.00×"
    );
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(*small > 0 && *large > 0 && *large < 2 * small, "{costs:?}");
    }
}
