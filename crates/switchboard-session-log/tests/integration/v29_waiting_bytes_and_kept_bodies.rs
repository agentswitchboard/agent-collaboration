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
                        sha512_hex: "b".repeat(128).parse().expect("digest"),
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
async fn a_stored_64_digit_receipt_digest_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "receipt-digest").await;
    let id = request(1);
    queue(
        &mut store,
        &key,
        &id,
        receipt("queued"),
        WaitingState::Queued,
    )
    .await;
    let path = folder
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let mut raw = SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap();
    sqlx::query("UPDATE session_command_receipts SET content_sha512 = ? WHERE request_id = ?")
        .bind("a".repeat(64))
        .bind(&id)
        .execute(&mut raw)
        .await
        .unwrap();
    raw.close().await.unwrap();

    let result = store.receipt(&key, &id).await;
    assert!(
        matches!(
            result,
            Err(SessionLogStoreError::InvalidRow("content_sha512"))
        ),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_stored_64_digit_body_digest_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "body-digest").await;
    let input = BodyBlobInput {
        blob_id: request(2).parse().unwrap(),
        session_key: key.clone(),
        request_id: request(1),
        sha512_hex: "b".repeat(128).parse().unwrap(),
        media_type: "text/plain".into(),
        name: "paste.txt".into(),
        is_text: true,
        body: b"body".to_vec(),
    };
    assert!(store.write_body_blob(&input, AT_MS).await.unwrap());
    let path = folder
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let mut raw = SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap();
    sqlx::query("UPDATE session_body_blobs SET sha512_hex = ? WHERE blob_id = ?")
        .bind("b".repeat(64))
        .bind(input.blob_id.as_str())
        .execute(&mut raw)
        .await
        .unwrap();
    raw.close().await.unwrap();

    let result = store.read_body_blob(&key, &input.blob_id, 0, None).await;
    assert!(
        matches!(result, Err(SessionLogStoreError::InvalidRow("sha512_hex"))),
        "{result:?}"
    );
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
        sha512_hex: "b".repeat(128).parse().expect("digest"),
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
