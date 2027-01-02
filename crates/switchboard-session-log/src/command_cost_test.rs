//! Compare actual calls on the production schema. Only seeding is outside the counter.
use crate::session_log_test_support::{AT_MS, event, store_with_session, user_message};
use crate::{
    CommandEndOutcome, CommandEvent, CommandReceipt, ReceiptAction,
    SessionLogEventPayload as Payload, SessionLogGroupMember, SessionLogStore,
};
use sqlx::Row;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn explain(store: &mut SessionLogStore, sql: &str) {
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
        .fetch_all(store.connection.get().await.expect("writer connection"))
        .await
        .expect("plan");
    for row in plan {
        eprintln!("  {}", row.get::<String, _>(3));
    }
}

#[tokio::test]
async fn command_cost_is_bounded_by_visible_results() {
    let mut samples = Vec::new();
    for n in [100_u64, 5000] {
        let (_dir, mut store, key) = store_with_session("history").await;
        let mut events = Vec::new();
        let mut request = String::new();
        for i in 1..=n {
            let mut item = user_message(&format!("user-{i}"), i, "text");
            item.turn = None;
            events.push(event(&store, Payload::ItemFinished { item }));
            request = store.ids().mint_text(AT_MS);
            let receipt = CommandReceipt {
                sender: "019abcde-f001-7a23-8b45-6789abcdef20"
                    .parse()
                    .expect("person"),
                content_sha256: "a".repeat(64).parse().expect("hash"),
                action: ReceiptAction::Close,
            };
            for command in [
                CommandEvent::Received { receipt },
                CommandEvent::Ended {
                    outcome: CommandEndOutcome::Done,
                },
            ] {
                let mut row = event(&store, Payload::Command { command });
                row.request_id = request.clone();
                events.push(row);
            }
        }
        // Keep one placed, still-unanswered prompt at the end of both histories.
        let placed = store.ids().mint_text(AT_MS);
        let turn_id: switchboard_session_payloads::TurnId = "last-turn".parse().expect("turn");
        for command in [
            CommandEvent::Received {
                receipt: CommandReceipt {
                    sender: "019abcde-f001-7a23-8b45-6789abcdef20"
                        .parse()
                        .expect("person"),
                    content_sha256: "b".repeat(64).parse().expect("hash"),
                    action: ReceiptAction::Prompt {
                        prompt: crate::AdmittedPrompt {
                            verb: crate::PromptVerb::Start { auto: true },
                            model: None,
                            mode: None,
                            display_alias: None,
                            sender_sequence: None,
                            expires_at_ms: u64::MAX,
                            parts: vec![crate::AdmittedPart::Text {
                                text: "text".into(),
                            }],
                        },
                    },
                },
            },
            CommandEvent::Claimed {
                turn_id: Some(turn_id.clone()),
                admission_id: store.ids().mint_text(AT_MS),
            },
            CommandEvent::Placed {
                turn_id,
                item_id: format!("user-{n}").parse().expect("item"),
            },
        ] {
            let mut row = event(&store, Payload::Command { command });
            row.request_id = placed.clone();
            events.push(row);
        }
        store
            .commit_group(
                &[SessionLogGroupMember::Events {
                    session_key: key.clone(),
                    events,
                }],
                AT_MS,
            )
            .await
            .expect("seed");
        let head = store.head(&key).await.expect("head").expect("session");
        assert_eq!(head.newest_event_number, n * 3 + 3);
        use crate::command_store as commands;
        use crate::session_log_test_support::{command_event, queued_command, save_commands};
        assert!(
            store
                .sessions_with_waiting_prompts()
                .await
                .unwrap()
                .is_empty()
        );
        let queued = (1..=2)
            .map(|order| {
                command_event(&store, &store.ids().mint_text(AT_MS), queued_command(order))
            })
            .collect();
        save_commands(&mut store, &key, queued).await;
        for (name, sql) in [
            ("archive", commands::ARCHIVED_SQL),
            ("receipt", commands::RECEIPT_SQL),
            ("placed", commands::PLACEMENTS_SQL),
            ("recovery", commands::RECOVERY_SQL),
            ("waiting sessions", commands::WAITING_SESSIONS_SQL),
        ] {
            eprintln!("{n} {name}");
            explain(&mut store, sql).await;
        }
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = steps.clone();
        store
            .connection
            .get()
            .await
            .expect("writer connection")
            .lock_handle()
            .await
            .expect("handle")
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let count = || steps.swap(0, Ordering::Relaxed);
        assert_eq!(
            store
                .receipt(&key, &request)
                .await
                .expect("receipt")
                .expect("hit")
                .request_id,
            request
        );
        assert_eq!(
            store
                .request_events(&key, &request)
                .await
                .expect("events")
                .len(),
            2
        );
        let hit = count();
        assert!(
            store
                .receipt(&key, "missing")
                .await
                .expect("miss")
                .is_none()
        );
        assert_eq!(
            store
                .completed_archive(&head.session_log_id)
                .await
                .expect("no archive"),
            None
        );
        let miss = count();
        let pending = store.placed_unseen_prompts(&key).await.expect("placements");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending.first().expect("placed").request_id, placed);
        let watched = store
            .sessions_with_placed_prompts()
            .await
            .expect("recovery");
        assert_eq!(watched, std::slice::from_ref(&key));
        let recovery = count();
        let queues = store
            .sessions_with_waiting_prompts()
            .await
            .expect("waiting keys");
        assert_eq!(queues, std::slice::from_ref(&key));
        let waiting = count();
        store
            .connection
            .get()
            .await
            .expect("writer connection")
            .lock_handle()
            .await
            .expect("handle")
            .remove_progress_handler();
        eprintln!("{n} VM steps hit={hit} miss={miss} recovery={recovery}");
        eprintln!("{n} waiting sessions VM steps={waiting}");
        samples.push([hit, miss, recovery, waiting]);
    }
    for (small, large) in samples[0].iter().zip(samples[1]) {
        assert!(*small > 0 && large > 0 && large < 2 * small, "{samples:?}")
    }
}

async fn seed_receipts(
    store: &mut SessionLogStore,
    key: &crate::SessionLogKey,
    finished: usize,
    claims: usize,
) {
    let mut events = Vec::new();
    for index in 0..(finished + claims) {
        let id = store.ids().mint_text(AT_MS);
        let CommandEvent::Queued { mut receipt, .. } =
            crate::session_log_test_support::queued_command(1)
        else {
            panic!("prompt")
        };
        let ReceiptAction::Prompt { prompt } = &mut receipt.action else {
            panic!("prompt")
        };
        prompt.verb = crate::PromptVerb::Start { auto: true };
        let last = if index < finished {
            CommandEvent::Ended {
                outcome: CommandEndOutcome::Done,
            }
        } else {
            CommandEvent::Claimed {
                turn_id: None,
                admission_id: store.ids().mint_text(AT_MS),
            }
        };
        for command in [CommandEvent::Received { receipt }, last] {
            events.push(crate::session_log_test_support::command_event(
                store, &id, command,
            ));
        }
    }
    crate::session_log_test_support::save_commands(store, key, events).await;
}

#[tokio::test]
async fn queued_claim_recovery_cost_on_two_consecutive_starts() {
    use crate::{command_projection::OPENING_RECEIPT_SQL, restart_recovery::RECOVER_CLAIMS_SQL};
    let mut samples = Vec::new();
    for (finished, claims) in [(100, 0), (5000, 0), (100, 500), (5000, 500)] {
        let (_dir, mut store, key) = store_with_session("claim-cost").await;
        seed_receipts(&mut store, &key, finished, claims).await;
        eprintln!("finished={finished} immediate_claims={claims}");
        explain(&mut store, RECOVER_CLAIMS_SQL).await;
        explain(&mut store, OPENING_RECEIPT_SQL).await;
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = steps.clone();
        store
            .connection
            .get()
            .await
            .expect("connection")
            .lock_handle()
            .await
            .expect("handle")
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let mut measurements = Vec::new();
        for start in 1..=2 {
            steps.store(0, Ordering::Relaxed);
            let candidates = sqlx::query(RECOVER_CLAIMS_SQL)
                .fetch_all(store.connection.get().await.expect("connection"))
                .await
                .expect("candidates");
            assert_eq!(candidates.len(), claims);
            let select = steps.swap(0, Ordering::Relaxed);
            let report = store.repair_open_work(AT_MS).await.expect("startup repair");
            let full = steps.swap(0, Ordering::Relaxed);
            assert_eq!(report.unreadable_claims, 0);
            assert_eq!(report.paused_sessions, 0);
            assert!(
                store
                    .waiting_prompts(&key)
                    .await
                    .expect("queue")
                    .entries
                    .is_empty()
            );
            eprintln!(
                "start={start} candidates={claims} select_steps={select} repair_steps={full}"
            );
            measurements.extend([select, full]);
        }
        store
            .connection
            .get()
            .await
            .expect("connection")
            .lock_handle()
            .await
            .expect("handle")
            .remove_progress_handler();
        samples.push(measurements);
    }
    let (pairs, remainder) = samples.as_chunks::<2>();
    assert!(remainder.is_empty());
    for [small_run, large_run] in pairs {
        for (small, large) in small_run.iter().zip(large_run) {
            assert!(
                *small > 0 && *large > 0 && *large < 2 * small,
                "{samples:?}"
            );
        }
    }
}

#[tokio::test]
async fn claim_was_held_cost_by_session_and_request_history() {
    use crate::command_projection::{CLAIM_WAS_HELD_SQL, claim_was_held};
    use crate::session_log_test_support::{command_event, queued_command, save_commands};
    use switchboard_session_payloads::{CommandRefusalCode, WaitingReason};
    for held in [false, true] {
        let mut one_claim = Vec::new();
        for (total, returns) in [(100_u32, 0_u32), (5000, 0), (5000, 250)] {
            let (_dir, mut store, key) = store_with_session("held-cost").await;
            let request = store.ids().mint_text(AT_MS);
            let mut events = vec![command_event(&store, &request, queued_command(1))];
            for attempt in 0..=returns {
                events.push(command_event(
                    &store,
                    &request,
                    CommandEvent::Claimed {
                        turn_id: None,
                        admission_id: store.ids().mint_text(AT_MS),
                    },
                ));
                if attempt < returns {
                    events.push(command_event(
                        &store,
                        &request,
                        CommandEvent::HandedBack {
                            queue_order: 1,
                            entry_version: attempt + 2,
                            reason: CommandRefusalCode::TurnRunning,
                        },
                    ));
                }
            }
            if held {
                events.push(command_event(
                    &store,
                    &request,
                    CommandEvent::EntryChanged {
                        target_request_id: request.parse().expect("request"),
                        change: crate::WaitingEntryChange::Held {
                            reason: WaitingReason::MayHaveBeenSent,
                        },
                    },
                ));
            }
            let own = events.len();
            for _ in own..usize::try_from(total).expect("event count") {
                events.push(event(
                    &store,
                    Payload::TitleChanged {
                        title: "other".into(),
                    },
                ));
            }
            save_commands(&mut store, &key, events).await;
            let head = store.head(&key).await.expect("read").expect("head");
            assert_eq!(head.newest_event_number, u64::from(total));
            explain(&mut store, CLAIM_WAS_HELD_SQL).await;
            let steps = Arc::new(AtomicUsize::new(0));
            let counter = steps.clone();
            let conn = store.connection.get().await.expect("writer");
            conn.lock_handle()
                .await
                .expect("handle")
                .set_progress_handler(1, move || {
                    counter.fetch_add(1, Ordering::Relaxed);
                    true
                });
            let result = claim_was_held(conn, &head.session_log_id, &request)
                .await
                .expect("probe");
            let count = steps.load(Ordering::Relaxed);
            conn.lock_handle()
                .await
                .expect("handle")
                .remove_progress_handler();
            assert_eq!(result, held);
            assert!(count > 0);
            eprintln!(
                "claim_was_held session_events={total} request_events={own} held={result} vm_steps={count}"
            );
            if returns == 0 {
                one_claim.push(count);
            }
        }
        assert!(
            matches!(one_claim.as_slice(), [small, large] if *large < 2 * small),
            "other events of the session cost steps: {one_claim:?}"
        );
    }
}
