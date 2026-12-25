use std::sync::atomic::Ordering;

use super::{count_steps, stop_counting};
use crate::{
    CommandEvent,
    session_log_test_support::{
        AT_MS, command_event, queued_command, save_commands, store_with_session,
    },
};

#[tokio::test]
async fn request_events_work_stays_bounded_as_other_requests_grow() {
    let small = measure_request_events(100).await;
    let large = measure_request_events(5_000).await;

    eprintln!("request_events 100/5000 unrelated events, VM steps (hit, miss) {small:?} {large:?}");
    for (before, after) in small.into_iter().zip(large) {
        assert!(
            before > 0 && after > 0 && after < 2 * before,
            "{before} -> {after}"
        );
    }
}

async fn measure_request_events(other_events: u64) -> [usize; 2] {
    // Keep the requested pair at opposite ends of one history.
    let (_folder, mut store, key) = store_with_session("request-events").await;
    let target = store.ids().mint_text(AT_MS);
    let missing = store.ids().mint_text(AT_MS);
    let claim = || CommandEvent::Claimed {
        turn_id: None,
        admission_id: "claim".into(),
    };
    let first = command_event(&store, &target, queued_command(1));
    let mut events = vec![first.clone()];
    for _ in 0..other_events / 2 {
        let request = store.ids().mint_text(AT_MS);
        events.push(command_event(&store, &request, queued_command(2)));
        events.push(command_event(&store, &request, claim()));
    }
    let last = command_event(&store, &target, claim());
    events.push(last.clone());
    save_commands(&mut store, &key, events).await;

    let steps = count_steps(&mut store).await;
    let found = store.request_events(&key, &target).await.expect("hit");
    let hit = steps.swap(0, Ordering::Relaxed);
    let absent = store.request_events(&key, &missing).await.expect("miss");
    let miss = steps.load(Ordering::Relaxed);
    stop_counting(&mut store).await;

    assert!(absent.is_empty());
    assert_eq!(found.len(), 2);
    for (row, (number, expected)) in found.iter().zip([(1, first), (other_events + 2, last)]) {
        assert_eq!(row.event_number, number);
        assert_eq!(row.event_id, expected.event_id);
        assert_eq!(row.record.request_id, target);
        assert_eq!(row.record.payload, expected.payload);
    }
    [hit, miss]
}
