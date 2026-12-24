//! FollowRun::baseline and replay_step, measured at the log's SQLite connection.
//! Hold the requested event fixed. Grow only one side of the join in each comparison.
use std::sync::atomic::Ordering;

use super::{append_items, check_plan, commit, count_steps, stop_counting};
use crate::{
    PlaceWindow, SessionLogEventPayload,
    session_log_test_support::{assistant_message, store_with_session},
};

#[tokio::test]
async fn older_baseline_work_stays_flat_before_and_after_the_join() {
    for (label, small, large) in [
        ("between baseline and join", (100, 0), (5_000, 0)),
        ("after join", (1, 100), (1, 5_000)),
    ] {
        let small = measure_follow(small.0, small.1).await;
        let large = measure_follow(large.0, large.1).await;
        eprintln!(
            "{label} 100/5000 VM steps (baseline including bound, replay): {small:?} {large:?}"
        );
        assert!(
            small.0 > 0 && large.0 > 0 && large.0 < 2 * small.0,
            "{label}: {small:?} {large:?}"
        );
        assert!(small.1 > 0 && large.1 > 0);
    }
}

async fn measure_follow(before_join: u64, after_join: u64) -> (usize, usize) {
    let (_folder, mut store, key) = store_with_session("baseline").await;
    let first = assistant_message("first", 42, "earlier");
    commit(
        &mut store,
        &key,
        SessionLogEventPayload::ItemFinished {
            item: first.clone(),
        },
    )
    .await;
    append_items(&mut store, &key, 42, before_join).await;
    let join = store.head(&key).await.expect("head").expect("session");
    assert_eq!(join.newest_event_number, 1 + before_join);
    assert_eq!(join.last_item_place, 42 + before_join);
    if after_join > 0 {
        append_items(&mut store, &key, join.last_item_place, after_join).await;
    }
    let history = &join.history_id;
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        super::super::BASELINE_PLACE_SQL
    )))
    .bind(history.as_str())
    .bind(1_i64)
    .fetch_all(&mut store.connection)
    .await
    .expect("older baseline bound plan");
    check_plan(
        &plan,
        &[
            "sqlite_autoindex_session_events_2",
            "sqlite_autoindex_session_items_2",
        ],
    );

    let steps = count_steps(&mut store).await;
    let cut = store
        .baseline_item_cut(history, 1)
        .await
        .expect("older bound");
    assert_eq!(cut.event_number, 1);
    assert_eq!(cut.last_item_place, 42);
    let baseline = store
        .items_as_of(
            history,
            cut,
            PlaceWindow::Newer {
                after: 0,
                limit: u32::MAX,
            },
        )
        .await
        .expect("baseline");
    let baseline_steps = steps.swap(0, Ordering::Relaxed);
    assert!(matches!(baseline.as_slice(), [only] if only.event_number == 1 && only.item == first));

    // ReadLimits::default replays 64 events per batch, stopping at the saved join.
    let mut after = cut.event_number;
    while after < join.newest_event_number {
        let limit = u32::try_from((join.newest_event_number - after).min(64)).expect("batch");
        let records = store
            .events_after(history, after, limit)
            .await
            .expect("replay");
        assert_eq!(records.len(), usize::try_from(limit).expect("size"));
        for event in records {
            after += 1;
            assert_eq!(event.event_number, after);
            assert_eq!(
                event
                    .record
                    .payload
                    .item()
                    .expect("replayed item")
                    .order
                    .get(),
                41 + after
            );
        }
    }
    let replay_steps = steps.swap(0, Ordering::Relaxed);
    stop_counting(&mut store).await;
    assert_eq!(after, 1 + before_join);
    (baseline_steps, replay_steps)
}
