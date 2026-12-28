//! What finding the open turn at a cut costs, and what its index adds to a save.
use std::sync::atomic::Ordering;

use super::{commit, count_steps, stop_counting};
use crate::{
    SessionLogKey, SessionLogSessionInput, SessionLogStore,
    session_log_test_support::{AT_MS, assistant_message, event, store_with_session},
};

#[tokio::test]
async fn turn_boundary_seeks_and_writes_are_bounded() {
    use crate::{SessionLogEventPayload as E, TurnEndOutcome};
    let mut samples = Vec::new();
    for size in [100_u64, 5000] {
        let (_folder, mut store, key) = store_with_session("turns").await;
        let history = store
            .head(&key)
            .await
            .expect("head")
            .expect("session")
            .history_id;
        let mut events = Vec::new();
        for i in 0..size / 2 {
            let turn_id: switchboard_session_payloads::TurnId =
                format!("turn-{i}").parse().expect("turn");
            events.push(event(
                &store,
                E::TurnStarted {
                    turn_id: turn_id.clone(),
                },
            ));
            events.push(event(
                &store,
                E::TurnEnded {
                    turn_id,
                    outcome: TurnEndOutcome::Ended,
                },
            ));
        }
        crate::session_log_test_support::save_commands(&mut store, &key, events).await;
        let steps = count_steps(&mut store).await;
        let mut sample = Vec::new();
        for at in [0, size / 2 + 1, size - 1, size] {
            let turn = crate::pinned_reads::open_turn_as_of(
                store.connection.get().await.expect("db"),
                &store.codec,
                &history,
                at,
            )
            .await
            .expect("turn");
            sample.push(steps.swap(0, Ordering::Relaxed));
            assert_eq!(
                turn.map(|id| id.as_str().to_owned()),
                (at % 2 == 1).then(|| format!("turn-{}", at / 2))
            );
        }
        stop_counting(&mut store).await;
        samples.push(sample);
    }
    eprintln!("turn lookup VM steps [miss, middle, late open, newest closed] 100/5000 {samples:?}");
    for (small, large) in samples[0].iter().zip(&samples[1]) {
        assert!(*small > 0 && *large > 0 && *large < 2 * small);
    }

    let mut writes = Vec::new();
    for indexed in [false, true] {
        let migrations = sqlx::migrate::Migrator::with_migrations(
            crate::schema::MIGRATOR
                .iter()
                .filter(|m| indexed || m.version <= 20261226000003)
                .cloned()
                .collect(),
        );
        let folder = tempfile::tempdir().expect("directory");
        let mut store = SessionLogStore::open_with_migrator(
            &folder.path().join(crate::SESSION_LOG_FILE_NAME),
            &migrations,
        )
        .await
        .expect("open");
        let key = SessionLogKey::new("write-cost");
        store
            .ensure_session(
                &SessionLogSessionInput {
                    session_key: key.clone(),
                    agent_kind: None,
                    agent_session_id: None,
                },
                AT_MS,
            )
            .await
            .expect("session");
        let turn_id: switchboard_session_payloads::TurnId = "turn-1".parse().expect("turn");
        let mut counts = Vec::new();
        for payload in [
            E::TurnStarted {
                turn_id: turn_id.clone(),
            },
            E::ItemFinished {
                item: assistant_message("a", 1, "ok"),
            },
            E::TurnEnded {
                turn_id,
                outcome: TurnEndOutcome::Ended,
            },
        ] {
            let before: i64 = sqlx::query_scalar("SELECT total_changes()")
                .fetch_one(store.connection.get().await.expect("db"))
                .await
                .expect("before");
            let steps = count_steps(&mut store).await;
            commit(&mut store, &key, payload).await;
            stop_counting(&mut store).await;
            let after: i64 = sqlx::query_scalar("SELECT total_changes()")
                .fetch_one(store.connection.get().await.expect("db"))
                .await
                .expect("after");
            counts.push(after - before);
            eprintln!(
                "turn index={indexed} changed rows={} VM steps={}",
                after - before,
                steps.load(Ordering::Relaxed)
            );
        }
        assert!(counts.iter().all(|n| *n > 0));
        writes.push(counts);
    }
    assert_eq!(writes[0], writes[1]);
}
