//! R66, A20: the bytes every session's waiting entries hold, a body kept by reference counted
//! whole, and a waiting row whose queued event is not a queued prompt refused rather than
//! counted. R78, R60, R67: the restart's body sweep keeps a pulled-back prompt's body, since the
//! composer got its reference back and a repeat of the pull-back names it again.

use sqlx::{Connection as _, SqliteConnection};
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, BodyBlobInput, BodyBlobRead, CommandEvent, CommandReceipt,
    PromptVerb, QueueChangeKind, ReceiptAction, SessionLogKey, SessionLogStore,
    SessionLogStoreError, WaitingEntryChange, WaitingState,
};
use switchboard_session_payloads::{DecimalCount, LargeBodyRef};

use crate::session_log_fixtures::{AT_MS, add_session, open_store};
use crate::v29_receipt_index::{authority, command, receipt, request, save};

const BODY_BYTES: u64 = 4096;

/// A queued prompt kept by reference: a short preview, and a body of `BODY_BYTES` in the store.
fn by_reference_receipt(blob_id: &str) -> CommandReceipt {
    CommandReceipt {
        action: ReceiptAction::Prompt {
            prompt: AdmittedPrompt {
                verb: PromptVerb::Queue,
                model: None,
                mode: None,
                parts: vec![AdmittedPart::ByReference {
                    body_ref: LargeBodyRef {
                        blob_id: blob_id.parse().expect("blob id"),
                        media_type: "text/plain".into(),
                        name: "paste.txt".into(),
                        full_bytes: DecimalCount::from(BODY_BYTES),
                        sha256_hex: "b".repeat(64).parse().expect("digest"),
                        part_order: 0,
                    },
                    preview: "the preview".into(),
                }],
                display_alias: None,
                sender_sequence: None,
                expires_at_ms: u64::MAX,
            },
        },
        ..receipt("unused")
    }
}

async fn queue(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    request_id: &str,
    receipt: CommandReceipt,
    state: WaitingState,
) {
    let order = store.next_queue_order(key).await.expect("order");
    save(
        store,
        key,
        request_id,
        command(CommandEvent::Queued {
            receipt,
            queue_order: order,
            state,
            authority: authority(),
        }),
    )
    .await
    .expect("queued");
}

/// Saves `actor`'s change of the waiting entry `target`, as the command owner does.
async fn change_entry(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    actor: &str,
    target: &str,
    change: QueueChangeKind,
    entry_change: WaitingEntryChange,
) {
    save(
        store,
        key,
        actor,
        command(CommandEvent::Received {
            receipt: CommandReceipt {
                action: ReceiptAction::QueueChange {
                    target_request_id: target.parse().expect("target"),
                    expected_version: 1,
                    change,
                },
                ..receipt("change")
            },
        }),
    )
    .await
    .expect("change received");
    save(
        store,
        key,
        actor,
        command(CommandEvent::EntryChanged {
            target_request_id: target.parse().expect("target"),
            change: entry_change,
        }),
    )
    .await
    .expect("entry changed");
}

#[tokio::test]
async fn the_waiting_total_counts_every_session_and_a_body_by_reference_whole() {
    // Arrange: a queued inline prompt in one session; a queued and a paused prompt kept by
    // reference in another; and one more that left the list.
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let first = add_session(&mut store, "first").await;
    let second = add_session(&mut store, "second").await;
    queue(
        &mut store,
        &first,
        &request(1),
        receipt("hello"),
        WaitingState::Queued,
    )
    .await;
    queue(
        &mut store,
        &second,
        &request(2),
        by_reference_receipt(&request(102)),
        WaitingState::Queued,
    )
    .await;
    queue(
        &mut store,
        &second,
        &request(3),
        by_reference_receipt(&request(103)),
        WaitingState::Paused,
    )
    .await;
    queue(
        &mut store,
        &first,
        &request(4),
        receipt("left the list"),
        WaitingState::Queued,
    )
    .await;
    change_entry(
        &mut store,
        &first,
        &request(5),
        &request(4),
        QueueChangeKind::Delete,
        WaitingEntryChange::Cancelled,
    )
    .await;

    // Act
    let total = store.total_waiting_bytes().await.expect("total");

    // Assert: "hello" and two whole bodies; never the previews, never the deleted entry.
    let whole_body = usize::try_from(BODY_BYTES).expect("bytes");
    assert_eq!(total, "hello".len() + 2 * whole_body);
}

#[tokio::test]
async fn a_waiting_row_whose_queued_event_is_not_a_queued_prompt_is_refused() {
    // Arrange: a waiting row pointed at the received event of another request.
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "corrupt").await;
    queue(
        &mut store,
        &key,
        &request(1),
        receipt("waits"),
        WaitingState::Queued,
    )
    .await;
    save(
        &mut store,
        &key,
        &request(2),
        command(CommandEvent::Received {
            receipt: receipt("acts at once"),
        }),
    )
    .await
    .expect("received");
    let path = folder
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let mut raw = SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .expect("raw connection");
    sqlx::query(
        "UPDATE session_waiting_prompts SET queued_event_id = \
         (SELECT event_id FROM session_events WHERE request_id = ?)",
    )
    .bind(request(2))
    .execute(&mut raw)
    .await
    .expect("point the row elsewhere");
    raw.close().await.expect("close");

    // Act
    let total = store.total_waiting_bytes().await;

    // Assert
    assert!(
        matches!(total, Err(SessionLogStoreError::InvalidRow(_))),
        "{total:?}"
    );
}

#[tokio::test]
async fn the_restart_sweep_keeps_a_pulled_back_body_and_releases_a_cancelled_one() {
    // Arrange: two prompts kept by reference wait; one is pulled back, one deleted.
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "swept").await;
    let body = |blob_id: &str, request_id: &str| BodyBlobInput {
        blob_id: blob_id.parse().expect("blob id"),
        session_key: key.clone(),
        request_id: request_id.to_owned(),
        sha256_hex: "b".repeat(64).parse().expect("digest"),
        media_type: "text/plain".into(),
        name: "paste.txt".into(),
        is_text: true,
        body: b"the whole body".to_vec(),
    };
    let pulled = body(&request(101), &request(1));
    let deleted = body(&request(102), &request(2));
    for (input, request_id) in [(&pulled, request(1)), (&deleted, request(2))] {
        assert!(store.write_body_blob(input, AT_MS).await.expect("write"));
        queue(
            &mut store,
            &key,
            &request_id,
            by_reference_receipt(input.blob_id.as_str()),
            WaitingState::Queued,
        )
        .await;
    }
    change_entry(
        &mut store,
        &key,
        &request(3),
        &request(1),
        QueueChangeKind::PullBack,
        WaitingEntryChange::PulledBack,
    )
    .await;
    change_entry(
        &mut store,
        &key,
        &request(4),
        &request(2),
        QueueChangeKind::Delete,
        WaitingEntryChange::Cancelled,
    )
    .await;

    // Act
    let report = store.repair_open_work(AT_MS).await.expect("repair");

    // Assert
    assert_eq!(
        report.bodies.released_ended, 1,
        "only the cancelled body is released"
    );
    assert_eq!(
        store
            .read_body_blob(&key, &pulled.blob_id, 0, None)
            .await
            .expect("read"),
        BodyBlobRead::Bytes {
            total_bytes: 14,
            bytes: b"the whole body".to_vec(),
        },
        "the pulled-back body stays readable"
    );
    assert_eq!(
        store
            .read_body_blob(&key, &deleted.blob_id, 0, None)
            .await
            .expect("read"),
        BodyBlobRead::Released
    );
}

#[tokio::test]
async fn row_fault_waiting_page_omits_only_the_request_with_an_unreadable_claim() {
    let folder = tempfile::tempdir().expect("folder");
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "waiting-page").await;
    for index in 1..=3 {
        queue(
            &mut store,
            &key,
            &request(index),
            receipt("waiting"),
            WaitingState::Queued,
        )
        .await;
    }
    save(
        &mut store,
        &key,
        &request(2),
        command(CommandEvent::Claimed {
            turn_id: None,
            admission_id: "a".into(),
        }),
    )
    .await
    .expect("claim");
    let head = store.head(&key).await.expect("head").expect("session");
    let path = folder
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let mut raw =
        SqliteConnection::connect_with(&sqlx::sqlite::SqliteConnectOptions::new().filename(path))
            .await
            .expect("connection");
    let changed = sqlx::query("UPDATE session_events SET encoding='future' WHERE event_number=4")
        .execute(&mut raw)
        .await
        .expect("unreadable claim");
    assert_eq!(changed.rows_affected(), 1);
    let before = store
        .waiting_prompts_as_of(&head.history_id, 3)
        .await
        .expect("earlier snapshot");
    assert_eq!(before.len(), 3);
    let after = store
        .waiting_prompts_as_of(&head.history_id, 4)
        .await
        .expect("page survives");
    assert_eq!(
        after
            .iter()
            .map(|entry| entry.request_id.to_string())
            .collect::<Vec<_>>(),
        [request(1), request(3)]
    );
    assert_eq!(
        store.waiting_prompts(&key).await.expect("action index"),
        after
    );
}

#[tokio::test]
async fn row_fault_restart_preserves_a_broken_queue_and_pauses_its_neighbour() {
    let folder = tempfile::tempdir().expect("folder");
    let mut store = open_store(folder.path()).await;
    let broken = add_session(&mut store, "broken").await;
    let good = add_session(&mut store, "good").await;
    queue(
        &mut store,
        &broken,
        &request(1),
        receipt("first"),
        WaitingState::Queued,
    )
    .await;
    queue(
        &mut store,
        &good,
        &request(2),
        receipt("second"),
        WaitingState::Queued,
    )
    .await;
    let mut raw = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(
            folder
                .path()
                .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        ),
    )
    .await
    .expect("connection");
    sqlx::query("UPDATE session_events SET body='invalid' WHERE request_id=?")
        .bind(request(1))
        .execute(&mut raw)
        .await
        .expect("damage");
    let report = store
        .repair_open_work(AT_MS + 1)
        .await
        .expect("partial pause");
    assert_eq!(report.paused_sessions, 1);
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT request_id,paused,entry_version FROM session_waiting_prompts ORDER BY request_id",
    )
    .fetch_all(&mut raw)
    .await
    .expect("unchanged damaged row");
    assert_eq!(rows, [(request(1), 0, 1), (request(2), 1, 2)]);
    assert_eq!(
        store
            .head(&broken)
            .await
            .expect("read")
            .expect("head")
            .newest_event_number,
        1
    );
}

#[tokio::test]
async fn row_fault_constraint_on_second_event_rolls_back_its_first_event_only() {
    use switchboard_session_log::{
        SessionLogEventPayload as Payload, SessionLogGroupMember as Member,
        SessionLogMemberOutcome as Outcome,
    };
    let folder = tempfile::tempdir().expect("folder");
    let mut store = open_store(folder.path()).await;
    let broken = add_session(&mut store, "broken").await;
    let good = add_session(&mut store, "good").await;
    let mut raw = SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(
            folder
                .path()
                .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        ),
    )
    .await
    .expect("connection");
    sqlx::raw_sql(
        "CREATE TRIGGER reject_turn BEFORE INSERT ON session_turns WHEN NEW.turn_id='denied'
        BEGIN SELECT RAISE(ABORT,'fixture constraint'); END",
    )
    .execute(&mut raw)
    .await
    .expect("failure during projection");
    let turn = |id: &str| {
        crate::session_log_fixtures::event_with_request(
            &store,
            "",
            Payload::TurnStarted {
                turn_id: id.parse().expect("turn"),
            },
        )
    };
    let members = [
        Member::Events {
            session_key: broken.clone(),
            events: vec![turn("first"), turn("denied")],
        },
        Member::Events {
            session_key: good,
            events: vec![turn("survivor")],
        },
    ];
    let outcomes = store
        .commit_group(&members, AT_MS)
        .await
        .expect("neighbour survives constraint");
    assert!(matches!(
        outcomes.as_slice(),
        [_, Outcome::EventsSaved { .. }]
    ));
    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT turn_id,event_number FROM session_events")
            .fetch_all(&mut raw)
            .await
            .expect("saved events");
    assert_eq!(rows, [("survivor".to_owned(), 1)]);
    let turns: Vec<String> = sqlx::query_scalar("SELECT turn_id FROM session_turns")
        .fetch_all(&mut raw)
        .await
        .expect("projections");
    assert_eq!(turns, ["survivor"]);
    assert_eq!(
        store
            .head(&broken)
            .await
            .expect("read")
            .expect("head")
            .newest_event_number,
        0
    );
}
