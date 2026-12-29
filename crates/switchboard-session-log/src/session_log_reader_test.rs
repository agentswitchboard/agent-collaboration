//! Only the store can examine the private pool and instrument its SQLite workers.
use super::SessionLogReader;
use crate::{
    PlaceWindow, SessionLogEventPayload,
    session_log_test_support::{assistant_message, event, save_commands, store_with_session},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[tokio::test]
async fn four_readers_cannot_write_or_starve_the_release_check() {
    let (_root, mut store, key) = store_with_session("limited").await;
    let reader = SessionLogReader::open(&store).await.unwrap();
    let mut leases = Vec::new();
    for _ in 0..4 {
        let mut connection = reader.acquire().await.unwrap();
        let err = sqlx::query("DELETE FROM session_headers")
            .execute(&mut *connection)
            .await
            .unwrap_err();
        assert_eq!(
            err.as_database_error().unwrap().code().as_deref(),
            Some("8")
        );
        leases.push(connection);
    }
    assert!(reader.pool.try_acquire().is_none());
    assert_eq!(
        reader.release_head(&key).await.unwrap(),
        store.head(&key).await.unwrap()
    );
    let fifth = reader.saved_head(&key);
    tokio::pin!(fifth);
    tokio::select! {
        biased;
        result=&mut fifth=>panic!("fifth call did not queue: {result:?}"),
        ()=tokio::task::yield_now()=>{}
    }
    drop(leases);
    assert_eq!(fifth.await.unwrap(), store.head(&key).await.unwrap());
    reader.close().await;
}

#[tokio::test]
async fn capture_and_page_do_fixed_work_and_only_the_baseline_scales_with_items() {
    for newest_at_end in [false, true] {
        compare_work(newest_at_end).await;
    }
}

async fn compare_work(newest_at_end: bool) {
    let mut costs = Vec::new();
    for count in [100_u64, 5000] {
        let (_root, mut store, key) = store_with_session("cost").await;
        // Keep the newest ten items at the same end of the item-id index at both sizes.
        let events = (1..=count)
            .map(|place| {
                let id = if newest_at_end { place } else { count - place };
                event(
                    &store,
                    SessionLogEventPayload::ItemFinished {
                        item: assistant_message(&format!("item-{id:04}"), place, "body"),
                    },
                )
            })
            .collect();
        save_commands(&mut store, &key, events).await;
        let reader = SessionLogReader::open(&store).await.unwrap();
        let steps = Arc::new(AtomicUsize::new(0));
        // Keep the other three connections checked out. Every measurement now
        // uses the same SQLite worker as the admission read, with schema loaded.
        let mut other_readers = Vec::new();
        for _ in 0..3 {
            other_readers.push(reader.acquire().await.unwrap());
        }
        assert_eq!(
            reader
                .saved_head(&key)
                .await
                .unwrap()
                .unwrap()
                .newest_event_number,
            count
        );
        let mut lease = reader.acquire().await.unwrap();
        let counter = steps.clone();
        lease
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        drop(lease);
        let position = reader.capture_position(&key).await.unwrap().unwrap();
        assert_eq!(position.cut.event_number, count);
        let capture = steps.swap(0, Ordering::Relaxed);
        let page = reader
            .items_as_of(
                &position.history_id,
                position.cut,
                PlaceWindow::Older {
                    before: None,
                    limit: 10,
                },
            )
            .await
            .unwrap();
        let page_work = steps.swap(0, Ordering::Relaxed);
        assert_eq!(
            page.iter().map(|row| row.place).collect::<Vec<_>>(),
            (count - 9..=count).rev().collect::<Vec<_>>()
        );
        let all = reader
            .items_as_of(
                &position.history_id,
                position.cut,
                PlaceWindow::Newer {
                    after: 0,
                    limit: u32::MAX,
                },
            )
            .await
            .unwrap();
        let baseline = steps.load(Ordering::Relaxed);
        assert_eq!(u64::try_from(all.len()).unwrap(), count);
        costs.push((capture, page_work, baseline));
        drop(other_readers);
        reader.close().await;
    }
    eprintln!(
        "newest_at_end={newest_at_end} 100/5000 SQLite steps (capture, page, baseline): {costs:?}"
    );
    let [small, large] = costs.as_slice() else {
        panic!("two sizes")
    };
    assert!(small.0 > 0 && small.1 > 0 && small.2 > 0);
    assert!(large.0 > 0 && large.1 > 0 && large.2 > 0);
    assert!(large.0 <= small.0 && large.1 <= small.1);
    assert!(large.2 <= 50 * small.2);
}

#[tokio::test]
async fn opening_a_reader_cannot_create_a_missing_log() {
    let (root, mut store, _) = store_with_session("missing").await;
    let missing = root.path().join("absent.sqlite");
    store.connection.path = missing.clone();
    assert!(matches!(
        SessionLogReader::open(&store).await,
        Err(crate::SessionLogStoreError::Store { .. })
    ));
    assert!(!missing.exists());
}

#[tokio::test]
async fn recent_folders_read_the_newest_two_hundred_headers_in_workspace_order() {
    use sqlx::Row;
    let workspace: workspace_ids::WorkspaceId =
        "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap();
    let mut costs = Vec::new();
    for extra in [100, 5000] {
        let (_root, mut store) = crate::session_log_test_support::opened_store().await;
        let db = store.connection.get().await.unwrap();
        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
          INSERT INTO session_headers(session_log_id,session_key,workspace_id,current_history_id,created_at,updated_at)
          SELECT printf('019abcde-f001-7a23-8b45-%012x',i), 'key-'||i,
            CASE WHEN i%2=0 THEN ? ELSE '019abcde-f001-7a23-8b45-6789abcdef22' END,
            printf('019abcde-f001-7a23-8b46-%012x',i),0,i/10 FROM ids")
            .bind(400+extra).bind(workspace.as_str()).execute(&mut *db).await.unwrap();
        let explain = format!("EXPLAIN QUERY PLAN {}", super::RECENT_SESSIONS);
        let plan = sqlx::query(sqlx::AssertSqlSafe(explain))
            .bind(workspace.as_str())
            .fetch_all(&mut *db)
            .await
            .unwrap();
        let details: Vec<_> = plan
            .iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect();
        eprintln!("workspace headers {details:?}");
        assert_eq!(details.len(), 1);
        assert!(
            details[0].contains("SEARCH session_headers USING INDEX session_headers_by_workspace")
        );
        let reader = SessionLogReader::open(&store).await.unwrap();
        let mut held = Vec::new();
        for _ in 0..3 {
            held.push(reader.acquire().await.unwrap());
        }
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = steps.clone();
        let mut connection = reader.acquire().await.unwrap();
        connection
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        drop(connection);
        let keys = reader.recent_session_keys(&workspace).await.unwrap();
        let mut connection = reader.acquire().await.unwrap();
        connection
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        costs.push(steps.load(Ordering::Relaxed));
        assert_eq!(keys.len(), 200);
        for (i, key) in keys.iter().enumerate() {
            assert_eq!(
                key.as_str(),
                format!("key-{}", 400 + extra - 2 * i32::try_from(i).unwrap())
            );
        }
        drop(connection);
        drop(held);
        reader.close().await;
    }
    eprintln!("200 headers with 100/5000 additional rows {costs:?}");
    assert!(costs[0] > 0 && costs[1] > 0 && costs[1] < 2 * costs[0]);
}

#[tokio::test]
async fn pinned_waits_visit_only_the_two_waits_and_their_boundary_events() {
    use crate::{SessionLogEventPayload as Payload, WaitCloseState};
    let (_root, mut store, key) = store_with_session("wait-cut").await;
    let mut events = Vec::new();
    for i in 0..1000 {
        events.push(event(
            &store,
            Payload::TitleChanged {
                title: format!("title {i}"),
            },
        ));
    }
    for id in ["first", "second"] {
        let mut wait = event(
            &store,
            Payload::ApprovalWaitOpened {
                private_ref: id.into(),
                turn_id: None,
                item_id: None,
            },
        );
        wait.context.router_run_id = Some("run".into());
        events.push(wait);
    }
    for i in 0..3 {
        events.push(event(
            &store,
            Payload::TitleChanged {
                title: format!("later {i}"),
            },
        ));
    }
    events.push(event(
        &store,
        Payload::ApprovalWaitClosed {
            private_ref: "first".into(),
            turn_id: None,
            item_id: None,
            local_state: WaitCloseState::Closed,
        },
    ));
    save_commands(&mut store, &key, events).await;
    let history = store.head(&key).await.unwrap().unwrap().history_id;
    let reader = SessionLogReader::open(&store).await.unwrap();
    let mut leases = Vec::new();
    for _ in 0..3 {
        leases.push(reader.acquire().await.unwrap());
    }
    let mut connection = reader.acquire().await.unwrap();
    let steps = Arc::new(AtomicUsize::new(0));
    let count = steps.clone();
    connection
        .lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            count.fetch_add(1, Ordering::Relaxed);
            true
        });
    drop(connection);
    for (cut, expected) in [
        (1000, vec![]),
        (1001, vec![("first", 1001)]),
        (1005, vec![("first", 1001), ("second", 1002)]),
        (1006, vec![("second", 1002)]),
    ] {
        steps.store(0, Ordering::Relaxed);
        let waits = reader.open_waits_at(&history, cut).await.unwrap();
        assert_eq!(
            waits
                .iter()
                .map(|row| (row.private_ref.as_str(), row.opened_at))
                .collect::<Vec<_>>(),
            expected
        );
        let work = steps.load(Ordering::Relaxed);
        assert!(
            (1..1000).contains(&work),
            "SQLite executed {work} steps for cut {cut}"
        );
    }
}

#[tokio::test]
async fn reply_is_scoped_ordered_and_never_truncated() {
    use crate::{SessionLogKey, TurnEndOutcome};
    use switchboard_session_payloads::{AssistantBody, BoundedText, ItemBody, TurnId};
    let (_root, mut store, key) = store_with_session("reply").await;
    let reader = SessionLogReader::open(&store).await.unwrap();
    let turn_id: TurnId = "turn-1".parse().unwrap();
    let events = [
        SessionLogEventPayload::TurnStarted {
            turn_id: turn_id.clone(),
        },
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("later", 2, " world"),
        },
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("earlier", 1, "hello"),
        },
        SessionLogEventPayload::TurnEnded {
            turn_id: turn_id.clone(),
            outcome: TurnEndOutcome::Ended,
        },
    ]
    .into_iter()
    .map(|payload| event(&store, payload))
    .collect();
    save_commands(&mut store, &key, events).await;
    let history = store.head(&key).await.unwrap().unwrap().history_id;
    assert_eq!(
        reader
            .turn_assistant_reply_text(&key, &history, &turn_id)
            .await
            .unwrap()
            .as_deref(),
        Some("hello world")
    );
    assert_eq!(
        reader
            .turn_assistant_reply_text(&SessionLogKey::new("other"), &history, &turn_id)
            .await
            .unwrap(),
        None
    );
    let mut item = assistant_message("later", 2, "");
    if let ItemBody::Assistant { body, .. } = &mut item.body {
        *body = AssistantBody::Message {
            text: BoundedText::whole("b".repeat(collaboration_protocol::MAX_CONTROL_FRAME_BYTES)),
        };
    }
    let correction = event(&store, SessionLogEventPayload::ItemCorrected { item });
    save_commands(&mut store, &key, vec![correction]).await;
    assert_eq!(
        reader
            .turn_assistant_reply_text(&key, &history, &turn_id)
            .await
            .unwrap(),
        None
    );
    reader.close().await;
}
