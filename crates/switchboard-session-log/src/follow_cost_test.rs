//! Measure an older follow's item query and its subsequent event replay separately.
use std::sync::atomic::Ordering;

use super::{append_items, check_plan, commit, count_steps, stop_counting};
use crate::{
    CommandEvent, ItemCut, PlaceWindow, SessionLogEventPayload, SessionLogKey, SessionLogStore,
    session_log_test_support::{
        AT_MS, assistant_message, command_event, queued_command, save_commands, store_with_session,
    },
};

#[derive(Clone, Copy, Debug)]
enum HistoryGrowth {
    PromptsBeforeBaseline,
    PromptsBeforeJoin,
    ItemsAfterJoin,
    ItemsBeforeJoin,
}

#[tokio::test]
async fn older_baseline_work_tracks_items_through_the_join_only() {
    for growth in [
        HistoryGrowth::PromptsBeforeBaseline,
        HistoryGrowth::PromptsBeforeJoin,
        HistoryGrowth::ItemsAfterJoin,
        HistoryGrowth::ItemsBeforeJoin,
    ] {
        let small = measure_follow(growth, 100).await;
        let large = measure_follow(growth, 5_000).await;
        eprintln!("{growth:?} 100/5000 VM steps (baseline, replay): {small:?} {large:?}");
        assert!(small.0 > 0 && large.0 > 0 && small.1 > 0 && large.1 > 0);
        if matches!(growth, HistoryGrowth::ItemsBeforeJoin) {
            assert!(
                large.0 <= 50 * small.0,
                "baseline grew faster than replayed item count"
            );
        } else {
            assert!(large.0 < 2 * small.0, "{growth:?}: {small:?} {large:?}");
        }
    }
}

// Match the verifier's workload: each prompt entered the queue and was then claimed.
async fn settle_prompts(store: &mut SessionLogStore, key: &SessionLogKey, count: u64) {
    let mut events = Vec::new();
    for _ in 0..count {
        let id = store.ids().mint_text(AT_MS);
        events.push(command_event(store, &id, queued_command(1)));
        events.push(command_event(
            store,
            &id,
            CommandEvent::Claimed {
                turn_id: None,
                admission_id: "claim".into(),
            },
        ));
    }
    save_commands(store, key, events).await;
    assert!(
        store
            .waiting_prompts(key)
            .await
            .expect("queue")
            .entries
            .is_empty()
    );
}

async fn measure_follow(growth: HistoryGrowth, size: u64) -> (usize, usize) {
    let (_folder, mut store, key) = store_with_session("baseline").await;
    // Always request the first item's event. Its number shifts only when we insert
    // completed commands before it. The baseline's one visible item stays fixed.
    let event_number = if matches!(growth, HistoryGrowth::PromptsBeforeBaseline) {
        settle_prompts(&mut store, &key, size).await;
        size * 2 + 1
    } else {
        1
    };
    let first = assistant_message("first", 42, "earlier");
    commit(
        &mut store,
        &key,
        SessionLogEventPayload::ItemFinished {
            item: first.clone(),
        },
    )
    .await;
    let (commands, items) = match growth {
        HistoryGrowth::PromptsBeforeJoin => {
            settle_prompts(&mut store, &key, size).await;
            (size * 2, 0)
        }
        HistoryGrowth::ItemsBeforeJoin => (0, size),
        HistoryGrowth::ItemsAfterJoin | HistoryGrowth::PromptsBeforeBaseline => (0, 1),
    };
    if items > 0 {
        append_items(&mut store, &key, 42, items).await;
    }
    let join = store.head(&key).await.expect("head").expect("session");
    assert_eq!(join.newest_event_number, event_number + commands + items);
    assert_eq!(join.last_item_place, 42 + items);
    if matches!(growth, HistoryGrowth::ItemsAfterJoin) {
        append_items(&mut store, &key, join.last_item_place, size).await;
    }
    let history = &join.history_id;
    let cut = ItemCut {
        event_number,
        last_item_place: join.last_item_place,
    };
    let window = PlaceWindow::Newer {
        after: 0,
        limit: u32::MAX,
    };
    let page = crate::pinned_reads::page_statement(window, cut.last_item_place).expect("places");
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        page.sql
    )))
    .bind(history.as_str())
    .bind(i64::try_from(event_number).expect("event"))
    .bind(page.after)
    .bind(page.through)
    .bind(i64::from(page.limit))
    .fetch_all(store.connection.get().await.expect("writer connection"))
    .await
    .expect("baseline items plan");
    check_plan(
        &plan,
        &[
            "SEARCH items USING INDEX session_items_by_place (history_id=? AND place>? AND place<?)",
            "SEARCH latest USING INDEX session_events_by_item (history_id=? AND item_id=? AND event_number",
        ],
    );

    let steps = count_steps(&mut store).await;
    let baseline = store
        .items_as_of(history, cut, window)
        .await
        .expect("baseline");
    let baseline_steps = steps.swap(0, Ordering::Relaxed);
    assert!(
        matches!(baseline.as_slice(), [only] if only.event_number == event_number && only.item == first)
    );

    // ReadLimits::default replays 64 events per batch, stopping at the saved join.
    let mut after = event_number;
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
            if commands > 0 {
                assert!(matches!(
                    event.record.payload,
                    SessionLogEventPayload::Command { .. }
                ));
            } else {
                assert_eq!(
                    event
                        .record
                        .payload
                        .item()
                        .expect("replayed item")
                        .order
                        .get(),
                    42 + (after - event_number)
                );
            }
        }
    }
    let replay_steps = steps.swap(0, Ordering::Relaxed);
    stop_counting(&mut store).await;
    assert_eq!(after, join.newest_event_number);
    (baseline_steps, replay_steps)
}
