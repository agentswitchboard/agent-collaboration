//! The queue projection and the retained place must agree with the same event prefix.
use crate::{
    CommandEndOutcome, CommandEvent, QueuePauseReason, SESSION_LOG_FILE_NAME,
    SessionLogEventPayload, SessionLogKey, SessionLogStore, SessionLogStoreError,
    WaitingEntryChange, WaitingState,
    session_log_test_support::{
        AT_MS, assistant_message, command_event, event, queued_command, save_commands,
        store_with_session,
    },
};
use hegel::{TestCase, generators as gs};
use std::{collections::BTreeMap, sync::Mutex};
use switchboard_session_payloads::CommandRefusalCode;

async fn check_capture(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    number: u64,
    highest: u64,
) -> Vec<crate::WaitingEntry> {
    let captured = store
        .capture_position(key)
        .await
        .expect("capture")
        .expect("log");
    assert_eq!(captured.cut.event_number, number);
    assert_eq!(captured.cut.last_item_place, highest);
    let folded = store
        .fold_waiting_prompts(&captured.history_id, number)
        .await
        .expect("receipt fold");
    assert_eq!(captured.waiting, folded, "event {number}");
    folded
}

enum Removal {
    Claim,
    Cancel,
    Expire,
    PullBack,
}

#[test]
fn pinned_waiting_entries_match_the_event_fold_at_every_cut_through_restart() {
    let reach = Mutex::new(BTreeMap::new());
    hegel::Hegel::new(|case: TestCase| {
        let orders = case.draw(
            gs::vecs(gs::integers::<u32>().min_value(1).max_value(100))
                .min_size(4)
                .max_size(10),
        );
        let first_place = case.draw(gs::integers::<u64>().min_value(3).max_value(10_000));
        let insert_at = case.draw(gs::integers::<usize>().max_value(orders.len()));
        let mut removals = vec![Removal::Claim, Removal::Cancel, Removal::Expire];
        if case.draw(gs::booleans()) {
            removals.push(Removal::PullBack);
        }
        let mut changes = Vec::new();
        while !removals.is_empty() {
            let index = case.draw(gs::integers::<usize>().max_value(removals.len() - 1));
            changes.push((
                removals.remove(index),
                case.draw(gs::integers::<usize>().max_value(orders.len() - 1)),
            ));
        }
        let reached = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(run_history(orders, first_place, insert_at, changes));
        let mut counts = reach.lock().expect("counts");
        for path in reached {
            *counts.entry(path).or_insert(0_usize) += 1;
        }
    })
    .settings(hegel::Settings::new().test_cases(40))
    .run();
    let counts = reach.into_inner().expect("counts");
    eprintln!("capture campaign, cases per path: {counts:?}");
    for path in [
        "replace", "restart", "pause", "resume", "claim", "cancel", "release", "expire", "skip",
        "correct",
    ] {
        assert!(counts.contains_key(path), "missed {path}");
    }
}

async fn run_history(
    gaps: Vec<u32>,
    place: u64,
    insert_at: usize,
    changes: Vec<(Removal, usize)>,
) -> Vec<&'static str> {
    let (folder, mut store, key) = store_with_session("generated").await;
    let mut reached = Vec::new();
    let mut number = 0;
    let mut highest = 0;
    let mut order = 0;
    let mut ids = Vec::new();
    assert!(check_capture(&mut store, &key, 0, 0).await.is_empty());
    for (index, gap) in gaps.into_iter().map(Some).chain([None]).enumerate() {
        if index == insert_at {
            let payload = SessionLogEventPayload::ItemFinished {
                item: assistant_message("high", place, "first"),
            };
            let item = event(&store, payload);
            save_commands(&mut store, &key, vec![item]).await;
            number += 1;
            highest = place;
            check_capture(&mut store, &key, number, highest).await;
            reached.push("skip");
        }
        let Some(gap) = gap else { break };
        order += gap;
        let id = store.ids().mint_text(AT_MS);
        let queued = command_event(&store, &id, queued_command(order));
        save_commands(&mut store, &key, vec![queued]).await;
        ids.push(id);
        number += 1;
        assert_eq!(
            check_capture(&mut store, &key, number, highest).await.len(),
            ids.len()
        );
    }
    let first = ids.first().expect("first").clone();
    for (name, expected_paused, command) in [
        (
            "pause",
            ids.len(),
            CommandEvent::QueuePaused {
                reason: QueuePauseReason::UserInterrupt,
            },
        ),
        (
            "release",
            ids.len() - 1,
            CommandEvent::EntryChanged {
                target_request_id: first.parse().expect("id"),
                change: WaitingEntryChange::Released,
            },
        ),
        ("resume", 0, CommandEvent::QueueResumed),
    ] {
        let entry = command_event(&store, &first, command);
        save_commands(&mut store, &key, vec![entry]).await;
        number += 1;
        let entries = check_capture(&mut store, &key, number, highest).await;
        let paused = entries
            .iter()
            .filter(|entry| entry.state == WaitingState::Paused)
            .count();
        assert_eq!(paused, expected_paused);
        reached.push(name);
    }

    store.close().await.expect("close");
    let mut store = SessionLogStore::open(&folder.path().join(SESSION_LOG_FILE_NAME))
        .await
        .expect("reopen");
    assert_eq!(
        store
            .repair_open_work(AT_MS)
            .await
            .expect("repair")
            .paused_sessions,
        1
    );
    number += 1;
    let entries = check_capture(&mut store, &key, number, highest).await;
    assert!(!entries.is_empty() && entries.iter().all(|e| e.state == WaitingState::Paused));
    reached.push("restart");
    assert_eq!(
        store
            .repair_open_work(AT_MS)
            .await
            .expect("second repair")
            .paused_sessions,
        0
    );
    assert_eq!(
        check_capture(&mut store, &key, number, highest).await,
        entries
    );
    for (removal, index) in changes {
        let id = ids.remove(index % ids.len());
        let change = |change| CommandEvent::EntryChanged {
            target_request_id: id.parse().expect("id"),
            change,
        };
        let (name, command) = match removal {
            Removal::Claim => (
                "claim",
                CommandEvent::Claimed {
                    turn_id: None,
                    admission_id: "claimed".into(),
                },
            ),
            Removal::Cancel => ("cancel", change(WaitingEntryChange::Cancelled)),
            Removal::Expire => ("expire", change(WaitingEntryChange::Expired)),
            Removal::PullBack => ("pull back", change(WaitingEntryChange::PulledBack)),
        };
        let entry = command_event(&store, &id, command);
        save_commands(&mut store, &key, vec![entry]).await;
        number += 1;
        assert_eq!(
            check_capture(&mut store, &key, number, highest).await.len(),
            ids.len()
        );
        reached.push(name);
    }
    for payload in [
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("low", place - 2, "late"),
        },
        SessionLogEventPayload::ItemCorrected {
            item: assistant_message("low", place - 2, "edited"),
        },
    ] {
        let item = event(&store, payload);
        save_commands(&mut store, &key, vec![item]).await;
        number += 1;
        check_capture(&mut store, &key, number, highest).await;
    }
    reached.push("correct");
    let queued = command_event(
        &store,
        &store.ids().mint_text(AT_MS),
        queued_command(order + 1),
    );
    save_commands(&mut store, &key, vec![queued]).await;
    assert!(
        !check_capture(&mut store, &key, number + 1, highest)
            .await
            .is_empty()
    );
    let replacement = store
        .replace_history(&key, false, AT_MS)
        .await
        .expect("replace");
    assert!(check_capture(&mut store, &key, 0, 0).await.is_empty());
    assert_eq!(
        store
            .head(&key)
            .await
            .expect("head")
            .expect("log")
            .history_id,
        replacement
    );
    reached.push("replace");
    reached
}

#[tokio::test]
async fn every_receipt_transition_including_refusal_and_failed_delivery_matches_the_fold() {
    let (_folder, mut store, key) = store_with_session("transitions").await;
    let [one, two, three, four, five, six] = std::array::from_fn(|_| store.ids().mint_text(AT_MS));
    let events = [
        (one.as_str(), queued_command(1)),
        (&two, queued_command(2)),
        (
            "",
            CommandEvent::QueuePaused {
                reason: QueuePauseReason::UserInterrupt,
            },
        ),
        (
            &one,
            CommandEvent::EntryChanged {
                target_request_id: two.parse().expect("target"),
                change: WaitingEntryChange::Released,
            },
        ),
        (&one, CommandEvent::QueueResumed),
        (
            &one,
            CommandEvent::EntryChanged {
                target_request_id: two.parse().expect("target"),
                change: WaitingEntryChange::Cancelled,
            },
        ),
        (
            &one,
            CommandEvent::Claimed {
                turn_id: None,
                admission_id: "claim".into(),
            },
        ),
        (&three, queued_command(1)),
        (
            &three,
            CommandEvent::Refused {
                sender: "019f0000-0000-7000-8000-0000000000aa"
                    .parse()
                    .expect("sender"),
                content_sha256: "0".repeat(64).parse().expect("digest"),
                reason: CommandRefusalCode::PermissionWithdrawn,
            },
        ),
        (&four, queued_command(1)),
        (
            &four,
            CommandEvent::Ended {
                outcome: CommandEndOutcome::FailedBeforeEffect {
                    reason: CommandRefusalCode::BodyHashMismatch,
                },
            },
        ),
        (&five, queued_command(1)),
        (&six, queued_command(2)),
    ];
    for (index, (request, command)) in events.into_iter().enumerate() {
        let entry = command_event(&store, request, command);
        save_commands(&mut store, &key, vec![entry]).await;
        check_capture(
            &mut store,
            &key,
            u64::try_from(index).expect("event") + 1,
            0,
        )
        .await;
    }
    assert_eq!(
        store
            .repair_open_work(AT_MS)
            .await
            .expect("repair")
            .paused_sessions,
        1
    );
    assert_eq!(check_capture(&mut store, &key, 14, 0).await.len(), 2);
}

async fn enqueue(store: &mut SessionLogStore, key: &SessionLogKey, count: u32) {
    let events = (1..=count)
        .map(|order| command_event(store, &store.ids().mint_text(AT_MS), queued_command(order)))
        .collect();
    save_commands(store, key, events).await;
}

#[tokio::test]
async fn the_queue_limit_is_checked_after_excluding_the_replaced_history() {
    let (_folder, mut store, key) = store_with_session("full").await;
    assert!(
        store
            .capture_position(&SessionLogKey::new("absent"))
            .await
            .expect("read")
            .is_none()
    );
    enqueue(&mut store, &key, 32).await;
    assert_eq!(check_capture(&mut store, &key, 32, 0).await.len(), 32);
    store
        .replace_history(&key, false, AT_MS)
        .await
        .expect("replace");
    assert!(check_capture(&mut store, &key, 0, 0).await.is_empty());
    enqueue(&mut store, &key, 32).await;
    assert_eq!(check_capture(&mut store, &key, 32, 0).await.len(), 32);
    assert_eq!(
        store
            .waiting_prompts(&key)
            .await
            .expect("session index")
            .len(),
        64
    );
    let overflow = command_event(&store, &store.ids().mint_text(AT_MS), queued_command(33));
    save_commands(&mut store, &key, vec![overflow]).await;
    assert!(matches!(
        store.capture_position(&key).await,
        Err(SessionLogStoreError::InvalidRow("waiting count"))
    ));
}

#[tokio::test]
async fn corrupt_live_queue_or_place_fails_closed_without_changing_receipts() {
    const WRONG_EVENT: &str = "UPDATE session_waiting_prompts SET queued_event_id = \
        (SELECT event_id FROM session_events WHERE event_number = 3) WHERE queue_order = 1";
    for damage in [
        "UPDATE session_waiting_prompts SET queue_order = 0 WHERE queue_order = 1",
        "UPDATE session_waiting_prompts SET entry_version = 0 WHERE queue_order = 1",
        "UPDATE session_waiting_prompts SET queue_order = 1 WHERE queue_order = 2",
        WRONG_EVENT,
        "UPDATE session_histories SET next_item_place = 0",
    ] {
        let (_folder, mut store, key) = store_with_session("damaged").await;
        enqueue(&mut store, &key, 2).await;
        // Keep the same request id when pointing at the wrong event, isolating its kind.
        let entries = check_capture(&mut store, &key, 2, 0).await;
        let pause = command_event(
            &store,
            entries.first().expect("first").request_id.as_str(),
            CommandEvent::QueuePaused {
                reason: QueuePauseReason::UserInterrupt,
            },
        );
        save_commands(&mut store, &key, vec![pause]).await;
        let history = store
            .head(&key)
            .await
            .expect("head")
            .expect("session")
            .history_id;
        let expected = check_capture(&mut store, &key, 3, 0).await;
        assert_eq!(
            sqlx::query(damage)
                .execute(store.connection.get().await.expect("writer connection"))
                .await
                .expect("damage")
                .rows_affected(),
            1
        );
        let Err(error @ SessionLogStoreError::InvalidRow(_)) = store.capture_position(&key).await
        else {
            panic!("expected an invalid row after {damage}");
        };
        if damage == WRONG_EVENT {
            assert_eq!(error.safe_log_detail(), "waiting entry's queued event");
        }
        assert_eq!(
            store
                .fold_waiting_prompts(&history, 3)
                .await
                .expect("events"),
            expected
        );
    }
}
