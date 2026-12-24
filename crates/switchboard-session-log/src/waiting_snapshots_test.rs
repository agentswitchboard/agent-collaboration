use super::*;
use crate::{
    CommandEndOutcome, QueuePauseReason, WaitingEntryChange,
    session_log_test_support::{
        AT_MS, command_event, queued_command, save_commands, seed_waiting_prompt,
        store_with_session,
    },
};
use switchboard_session_payloads::CommandRefusalCode;

fn plan_details(rows: &[sqlx::sqlite::SqliteRow]) -> Vec<String> {
    let details: Vec<String> = rows.iter().map(|row| row.get("detail")).collect();
    eprintln!("{details:?}");
    assert!(
        details
            .iter()
            .all(|line| !line.contains("SCAN ") && !line.contains("TEMP B-TREE"))
    );
    details
}

#[tokio::test]
async fn waiting_snapshot_and_body_are_point_reads_and_capture_uses_queue_order() {
    let (_folder, mut store, key) = store_with_session("plan").await;
    let head = store.head(&key).await.expect("head").expect("session");
    let id = store.ids().mint_text(AT_MS);
    let explain = |sql: &str| sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")));
    let seek = explain(WAITING_SNAPSHOT_AS_OF_SQL)
        .bind(head.history_id.as_str())
        .bind(206_i64)
        .fetch_all(&mut store.connection)
        .await
        .expect("pin plan");
    assert_eq!(
        plan_details(&seek),
        [
            "SEARCH session_waiting_snapshots USING INDEX sqlite_autoindex_session_waiting_snapshots_2 (history_id=? AND event_number<?)"
        ]
    );
    let body = explain(WAITING_EVENT_BY_ID_SQL)
        .bind(&id)
        .fetch_all(&mut store.connection)
        .await
        .expect("body plan");
    assert_eq!(
        plan_details(&body),
        ["SEARCH session_events USING INDEX sqlite_autoindex_session_events_1 (event_id=?)"]
    );
    let capture = explain(CURRENT_ENTRIES_SQL)
        .bind(&head.session_log_id)
        .bind(head.history_id.as_str())
        .fetch_all(&mut store.connection)
        .await
        .expect("capture plan");
    let details = plan_details(&capture);
    assert!(
        details
            .iter()
            .any(|line| line.contains("session_waiting_prompts_by_order"))
    );
    assert!(
        details
            .iter()
            .any(|line| line.contains("sqlite_autoindex_session_events_1 (event_id=?)"))
    );
    let insert = explain(INSERT_SNAPSHOT_SQL)
        .bind(id)
        .bind(head.history_id.as_str())
        .bind(1_i64)
        .bind("[]")
        .bind(AT_MS)
        .bind(AT_MS)
        .fetch_all(&mut store.connection)
        .await
        .expect("insert plan");
    assert!(plan_details(&insert).is_empty(), "single VALUES insert");
}

#[tokio::test]
async fn pinned_waiting_entries_match_the_event_fold_at_every_cut_through_restart() {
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
    ]
    .into_iter()
    .map(|(id, command)| command_event(&store, id, command))
    .collect();
    save_commands(&mut store, &key, events).await;
    assert_eq!(
        store
            .repair_open_work(AT_MS)
            .await
            .expect("restart")
            .paused_sessions,
        1
    );
    let head = store.head(&key).await.expect("head").expect("session");
    assert_eq!(head.newest_event_number, 14);
    for n in 0..=head.newest_event_number {
        let actual = store
            .waiting_prompts_as_of(&head.history_id, n)
            .await
            .expect("snapshot");
        let expected = store
            .fold_waiting_prompts(&head.history_id, n)
            .await
            .expect("events");
        assert_eq!(actual, expected, "at event {n}");
    }
}

#[tokio::test]
async fn corrupt_waiting_pointers_are_refused_without_changing_the_event_oracle() {
    let (_folder, mut store, key) = store_with_session("invalid").await;
    let expected = seed_waiting_prompt(&mut store, &key, 0).await;
    let head = store.head(&key).await.expect("head").expect("session");
    let json: String = sqlx::query_scalar(WAITING_SNAPSHOT_AS_OF_SQL)
        .bind(head.history_id.as_str())
        .bind(4_i64)
        .fetch_one(&mut store.connection)
        .await
        .expect("snapshot");
    assert!(!json.contains("prompt 2"));
    let mut entries: Vec<WaitingPointer> = serde_json::from_str(&json).expect("metadata");
    let event_id = entries[0].queued_event_id.clone();
    entries[0].queued_event_number = NonZeroU64::MIN;
    for damaged in [
        "not json".to_owned(),
        json.replace(&event_id, "invalid"),
        json.replace(&event_id, &store.ids().mint_text(AT_MS)),
        json.replace("\"version\":1", "\"version\":0"),
        serde_json::to_string(&entries).expect("mismatched number"),
    ] {
        assert_ne!(damaged, json);
        sqlx::query("UPDATE session_waiting_snapshots SET entries_json = ? WHERE history_id = ? AND event_number = 3")
            .bind(damaged).bind(head.history_id.as_str()).execute(&mut store.connection).await.expect("damage");
        assert!(matches!(
            store.waiting_prompts_as_of(&head.history_id, 4).await,
            Err(SessionLogStoreError::InvalidRow(_))
        ));
    }
    assert_eq!(
        store
            .rebuild_waiting_prompts_from_log(&key)
            .await
            .expect("independent oracle"),
        [expected]
    );
}
