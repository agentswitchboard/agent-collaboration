//! Compare actual calls on the production schema. Only seeding is outside the counter.
use crate::session_log_test_support::{AT_MS, event, store_with_session, user_message};
use crate::{
    BodyBlobRead, CommandEndOutcome, CommandEvent, CommandReceipt, PlaceWindow, ReceiptAction,
    SessionLogEventPayload as Payload, SessionLogGroupMember, SessionLogStore,
};
use sqlx::Row;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn explain(store: &mut SessionLogStore, sql: &str) {
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
        .fetch_all(&mut store.connection)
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
        let blob = store.ids().mint_text(AT_MS).parse().expect("blob id");
        let digest = "a".repeat(128);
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
                action: ReceiptAction::SideChat { side_chat_id: None },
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
        sqlx::query("INSERT INTO session_body_blobs (blob_id,session_log_id,request_id,body_digest_hex,media_type,name,full_bytes,is_text,body,released,created_at,updated_at,private_answer)
            SELECT receipt_row_id,session_log_id,request_id,?,'text/markdown','',1,0,x'61',0,1,1,1 FROM session_command_receipts WHERE request_id<>?")
            .bind(&digest).bind(&request).execute(&mut store.connection).await.expect("other answers");
        let window = PlaceWindow::Older {
            before: None,
            limit: 24,
        };
        let (sql, _, _) = crate::pinned_reads::item_window_sql(window);
        use crate::{command_store as commands, private_answers as answers};
        for (name, sql) in [
            ("archive", commands::ARCHIVED_SQL),
            ("receipt", commands::RECEIPT_SQL),
            ("events", commands::EVENTS_SQL),
            ("save", answers::SAVE_SQL),
            ("answer", answers::ANSWER_SQL),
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
            .lock_handle()
            .await
            .expect("handle")
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let count = || steps.swap(0, Ordering::Relaxed);
        store
            .save_private_answer(&key, &request, &blob, &digest, "answer", AT_MS)
            .await
            .expect("save");
        let save = count();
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
        assert_eq!(
            store
                .private_answer(&key, &request, &blob, &digest)
                .await
                .expect("answer")
                .as_deref(),
            Some(&b"answer"[..])
        );
        let hit = count();
        assert!(
            store
                .receipt(&key, "missing")
                .await
                .expect("miss")
                .is_none()
        );
        assert!(
            store
                .private_answer(&key, "missing", &blob, &digest)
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
            .lock_handle()
            .await
            .expect("handle")
            .remove_progress_handler();
        assert_eq!(
            store
                .read_body_blob(&key, &blob, 0, None)
                .await
                .expect("public read"),
            BodyBlobRead::NotFound
        );
        eprintln!(
            "{n} VM steps save={save} hit={hit} miss={miss} recovery={recovery} snapshot={snapshot}"
        );
        samples.push([save, hit, miss, recovery, snapshot]);
    }
    for (small, large) in samples[0].iter().zip(samples[1]) {
        assert!(*small > 0 && large > 0 && large < 2 * small, "{samples:?}")
    }
}

#[tokio::test]
async fn private_answer_bound_is_in_utf8_bytes_and_the_public_reader_cannot_access_it() {
    let (_dir, mut store, key) = store_with_session("private").await;
    let request = store.ids().mint_text(AT_MS);
    let blob = store.ids().mint_text(AT_MS).parse().expect("id");
    let digest = "e".repeat(128);
    let answer = "é".repeat(65536);
    let oversized = format!("{answer}é");
    assert!(
        store
            .save_private_answer(&key, &request, &blob, &digest, &oversized, AT_MS)
            .await
            .is_err()
    );
    store
        .save_private_answer(&key, &request, &blob, &digest, &answer, AT_MS)
        .await
        .expect("at limit");
    assert_eq!(
        store
            .private_answer(&key, &request, &blob, &digest)
            .await
            .expect("private read")
            .as_deref(),
        Some(answer.as_bytes())
    );
    assert_eq!(
        store
            .read_body_blob(&key, &blob, 0, None)
            .await
            .expect("public read"),
        BodyBlobRead::NotFound
    );
}
