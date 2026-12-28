//! The queue projection and the retained place must agree with the same event prefix.
use crate::{
    CommandEndOutcome, CommandEvent, QueuePauseReason, SESSION_LOG_FILE_NAME,
    SessionLogEventPayload, SessionLogKey, SessionLogStore, SessionLogStoreError,
    WaitingEntryChange, WaitingState,
    session_log_test_support::{
        AT_MS, assistant_message, command_event, event, queued_command, save_commands, shell_call,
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
    /// Claimed, and then handed back because the agent surely never got it.
    HandBack,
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
        let mut removals = vec![
            Removal::Claim,
            Removal::Cancel,
            Removal::Expire,
            Removal::HandBack,
        ];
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
        "replace",
        "restart",
        "pause",
        "resume",
        "claim",
        "cancel",
        "release",
        "expire",
        "hand back",
        "skip",
        "correct",
        "opened again",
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
                waiting_reason: None,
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
        // Only a hand-back takes nothing away, so it can come after the last entry left.
        if ids.is_empty() {
            continue;
        }
        let position = index % ids.len();
        let id = ids.get(position).expect("waiting").clone();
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
            Removal::HandBack => {
                let waiting = check_capture(&mut store, &key, number, highest).await;
                let entry = waiting.get(index % waiting.len()).expect("waiting");
                let commands = [
                    CommandEvent::Claimed {
                        turn_id: None,
                        admission_id: "not sent".into(),
                    },
                    CommandEvent::HandedBack {
                        queue_order: entry.order,
                        entry_version: entry.version + 1,
                        reason: CommandRefusalCode::TurnRunning,
                    },
                ];
                for (command, left) in commands.into_iter().zip([ids.len() - 1, ids.len()]) {
                    let saved = command_event(&store, entry.request_id.as_str(), command);
                    save_commands(&mut store, &key, vec![saved]).await;
                    number += 1;
                    assert_eq!(
                        check_capture(&mut store, &key, number, highest).await.len(),
                        left
                    );
                }
                reached.push("hand back");
                continue;
            }
        };
        ids.remove(position);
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
    let history = store.head(&key).await.unwrap().unwrap().history_id;
    let original = shell_call(
        "tool",
        place - 1,
        "pwd",
        switchboard_session_payloads::ToolState::Pending,
    );
    let updated = shell_call(
        "tool",
        place - 1,
        "pwd -P",
        switchboard_session_payloads::ToolState::Pending,
    );
    for item in [original.clone(), updated.clone()] {
        let opened = event(&store, SessionLogEventPayload::ItemOpened { item });
        save_commands(&mut store, &key, vec![opened]).await;
        number += 1;
        check_capture(&mut store, &key, number, highest).await;
    }
    for (cut, expected) in [(number - 1, original), (number, updated)] {
        let observed = store
            .item_as_of(&history, "tool", cut)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(observed.item, expected);
        assert_eq!(observed.event_number, cut);
    }
    assert_eq!(
        store.view(&history).await.unwrap(),
        store.rebuild_view_from_log(&history).await.unwrap()
    );
    reached.push("opened again");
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
                waiting_reason: None,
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
        (
            &one,
            CommandEvent::HandedBack {
                queue_order: 1,
                entry_version: 4,
                reason: CommandRefusalCode::TurnRunning,
            },
        ),
        (
            &one,
            CommandEvent::Claimed {
                turn_id: None,
                admission_id: "claim again".into(),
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
    let recovered = check_capture(&mut store, &key, 17, 0).await;
    assert_eq!(recovered.len(), 3);
    let mut iter = recovered.iter();
    let orphan = iter.next().expect("uncertain first entry");
    assert_eq!(orphan.request_id.as_str(), one);
    assert_eq!(
        orphan.hold_reason,
        Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent)
    );
    assert_eq!(
        iter.map(|entry| entry.request_id.as_str())
            .collect::<Vec<_>>(),
        [five.as_str(), six.as_str()]
    );
    assert_eq!(
        recovered,
        store.waiting_prompts(&key).await.expect("waiting").entries
    );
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
            .entries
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

/// Two waiting prompts and a pause: three events, the third under the first prompt's id.
async fn paused_pair() -> (
    tempfile::TempDir,
    SessionLogStore,
    SessionLogKey,
    Vec<crate::WaitingEntry>,
) {
    let (folder, mut store, key) = store_with_session("damaged").await;
    enqueue(&mut store, &key, 2).await;
    let entries = check_capture(&mut store, &key, 2, 0).await;
    let pause = command_event(
        &store,
        entries.first().expect("first").request_id.as_str(),
        CommandEvent::QueuePaused {
            waiting_reason: None,
            reason: QueuePauseReason::UserInterrupt,
        },
    );
    save_commands(&mut store, &key, vec![pause]).await;
    let expected = check_capture(&mut store, &key, 3, 0).await;
    (folder, store, key, expected)
}

async fn alter(store: &mut SessionLogStore, sql: &'static str) {
    assert_eq!(
        sqlx::query(sql)
            .execute(store.connection.get().await.expect("writer connection"))
            .await
            .expect("damage")
            .rows_affected(),
        1
    );
}

#[tokio::test]
async fn a_damaged_waiting_row_is_left_out_and_named_without_changing_receipts() {
    for (damage, bad) in [
        (
            "UPDATE session_waiting_prompts SET queue_order = 0 WHERE queue_order = 1",
            0,
        ),
        (
            "UPDATE session_waiting_prompts SET entry_version = 0 WHERE queue_order = 1",
            0,
        ),
        (
            "UPDATE session_waiting_prompts SET queue_order = 1 WHERE queue_order = 2",
            1,
        ),
        // The pause carries the same request id, so only the kind of the event is wrong.
        (
            "UPDATE session_waiting_prompts SET queued_event_id = \
             (SELECT event_id FROM session_events WHERE event_number = 3) WHERE queue_order = 1",
            0,
        ),
    ] {
        let (_folder, mut store, key, mut expected) = paused_pair().await;
        alter(&mut store, damage).await;

        let captured = store
            .capture_position(&key)
            .await
            .expect("the session stays readable")
            .expect("log");

        let folded = store
            .fold_waiting_prompts(&captured.history_id, 3)
            .await
            .expect("events");
        assert_eq!(folded, expected, "the receipts still name both: {damage}");
        let left_out = expected.remove(bad);
        assert_eq!(captured.waiting, expected, "{damage}");
        assert_eq!(
            captured.unreadable_request_ids,
            [left_out.request_id.to_string()],
            "{damage}"
        );
    }
}

#[tokio::test]
async fn a_damaged_place_still_refuses_the_whole_capture() {
    let (_folder, mut store, key, _) = paused_pair().await;
    alter(
        &mut store,
        "UPDATE session_histories SET next_item_place = 0",
    )
    .await;
    assert!(matches!(
        store.capture_position(&key).await,
        Err(SessionLogStoreError::InvalidRow(_))
    ));
}

#[tokio::test]
async fn a_failed_read_is_never_taken_for_a_damaged_row() {
    let (_folder, mut store, key, _) = paused_pair().await;
    sqlx::query("ALTER TABLE session_waiting_prompts RENAME COLUMN paused TO hidden")
        .execute(store.connection.get().await.expect("writer connection"))
        .await
        .expect("fault");
    assert!(store.capture_position(&key).await.is_err());
    assert!(store.waiting_prompts(&key).await.is_err());
    assert!(store.total_waiting_bytes().await.is_err());
}
