//! Compare actual calls on the production schema. Only seeding is outside the counter.
use crate::session_log_test_support::{AT_MS, event, store_with_session, user_message};
use crate::{
    CommandEndOutcome, CommandEvent, CommandReceipt, PlaceWindow, ReceiptAction,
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
        let window = PlaceWindow::Older {
            before: None,
            limit: 24,
        };
        let (sql, _, _) = crate::pinned_reads::item_window_sql(window);
        use crate::command_store as commands;
        for (name, sql) in [
            ("archive", commands::ARCHIVED_SQL),
            ("receipt", commands::RECEIPT_SQL),
            ("events", commands::EVENTS_SQL),
            ("placed", commands::PLACEMENTS_SQL),
            ("recovery", commands::RECOVERY_SQL),
            ("snapshot", sql.as_str()),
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
        let page = store
            .items_as_of(&head.history_id, head.newest_event_number, window)
            .await
            .expect("page");
        assert_eq!(page.len(), 24);
        assert_eq!(page.first().expect("latest").place, n);
        let snapshot = count();
        store
            .connection
            .get()
            .await
            .expect("writer connection")
            .lock_handle()
            .await
            .expect("handle")
            .remove_progress_handler();
        eprintln!("{n} VM steps hit={hit} miss={miss} recovery={recovery} snapshot={snapshot}");
        samples.push([hit, miss, recovery, snapshot]);
    }
    for (small, large) in samples[0].iter().zip(samples[1]) {
        assert!(*small > 0 && large > 0 && large < 2 * small, "{samples:?}")
    }
}
