use crate::{
    LocalOutboxRefusal, MachineLocalOutbox, MachineLocalStore, NewOutboxItem, OutboxInsert,
    OutboxRefusal, OutboxRequestStatus, OutboxStorage, OutboxStoreError, OutboxWriteOutcome,
    OutgoingOutcome, PendingWriteState,
};
use serde_json::json;
use std::collections::BTreeSet;
use workspace_ids::RequestId;
use workspace_model::{Caller, ChangePosition};

#[path = "outbox_claim_exclusion_test.rs"]
mod claim_exclusion_cases;
#[path = "outbox_claim_threshold_test.rs"]
mod claim_threshold_cases;
#[path = "outbox_deadline_contract_test.rs"]
mod deadline_cases;

const MARK: i64 = 1_763_380_800_000;
const SIXTY_DAYS_MS: i64 = 60 * 24 * 60 * 60 * 1000;

fn uuid_v7(seed: u16) -> String {
    let mut random = [0_u8; 10];
    random[..2].copy_from_slice(&seed.to_be_bytes());
    uuid::Builder::from_unix_timestamp_millis(1_763_380_000_000 + u64::from(seed), &random)
        .into_uuid()
        .to_string()
}
fn caller(seed: u16) -> Caller {
    serde_json::from_value(json!({"kind": "session", "value": {
        "machineId": uuid_v7(50_000), "sessionId": format!("s{seed}")}}))
    .unwrap()
}
fn post(request: &str, workspace: u16, body: &str) -> crate::OutboxQueuedWrite {
    serde_json::from_value(json!({"kind": "workspace", "request": {
        "requestId": request, "workspaceId": uuid_v7(workspace),
        "operation": {"kind": "threadPost", "threadId": uuid_v7(60_002), "body": body, "addressees": []}}}))
    .unwrap()
}
fn item(seed: u16, body: &str, flush_at: i64) -> NewOutboxItem {
    let request = uuid_v7(seed);
    NewOutboxItem {
        request: request.parse().unwrap(),
        caller: caller(1),
        payload: post(&request, 60_001, body),
        flush_at_ms: flush_at,
        notify_sender: true,
    }
}
/// A direct message: 15 minutes from its creation stamp (outbox_deadline).
fn message(seed: u16, body: &str, flush_at: i64) -> NewOutboxItem {
    let request = uuid_v7(seed);
    NewOutboxItem {
        request: request.parse().unwrap(),
        caller: caller(1),
        payload: crate::OutboxQueuedWrite::SendMessage {
            request_id: request.parse().unwrap(),
            message: serde_json::from_value(json!({
                "to": {"machineId": uuid_v7(50_001), "sessionId": "r1"},
                "body": body, "delivery": "auto", "replyTo": null
            }))
            .unwrap(),
        },
        flush_at_ms: flush_at,
        notify_sender: true,
    }
}
const FIFTEEN_MINUTES_MS: i64 = 15 * 60 * 1000;
fn answer() -> crate::OutboxAccepted {
    crate::OutboxAccepted::ThreadPost {
        post_id: uuid_v7(60_004).parse().unwrap(),
        position: ChangePosition::ZERO,
        actors: Vec::new(),
    }
}

fn ids(items: &[&NewOutboxItem]) -> Vec<RequestId> {
    items.iter().map(|item| item.request.clone()).collect()
}

/// Stored, sent and answered, read back through every view, in order.
pub(crate) async fn lifecycle_and_views(store: &mut dyn OutboxStorage) {
    let first = item(1, "first text", MARK);
    let second = item(2, "second text", MARK + 60_000);
    assert_eq!(
        store.insert(&first, MARK - 2_000).await.unwrap(),
        OutboxInsert::Stored
    );
    assert_eq!(
        store.insert(&second, MARK - 1_000).await.unwrap(),
        OutboxInsert::Stored
    );
    assert_eq!(
        store.waiting().await.unwrap().expect_clean(),
        vec![
            (first.flush_at_ms, first.request.clone()),
            (second.flush_at_ms, second.request.clone())
        ]
    );
    let sent = store.mark_sent(&ids(&[&first]), MARK).await.unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].payload, first.payload.clone());
    assert_eq!(
        store
            .request_status(&first.caller, &first.request)
            .await
            .unwrap(),
        OutboxRequestStatus::Sent
    );
    assert_eq!(
        store
            .sent_without_answer()
            .await
            .unwrap()
            .expect_clean()
            .into_iter()
            .map(|claim| claim.key.request_id)
            .collect::<Vec<_>>(),
        ids(&[&first])
    );
    store
        .record_outcome(
            &first.request,
            &OutboxWriteOutcome::from_accepted(&first.payload, answer()).unwrap(),
            MARK + 1_000,
        )
        .await
        .unwrap();

    let pending = store.pending_for(&first.caller).await.unwrap();
    let outgoing = store.outgoing_for(&first.caller, 10).await.unwrap();

    assert_eq!(
        pending
            .iter()
            .map(|write| write.request_id.clone())
            .collect::<Vec<_>>(),
        ids(&[&first, &second]),
        "pending keeps the order writes were stored"
    );
    assert_eq!(pending[0].state, PendingWriteState::Answered(answer()));
    assert!(
        matches!(&pending[1].state, PendingWriteState::Unsent { body } if body.as_str() == "second text")
    );
    assert_eq!(outgoing.len(), 1);
    assert_eq!(outgoing[0].outcome, OutgoingOutcome::Answered(answer()));
    assert_eq!(outgoing[0].answered_at_ms, Some(MARK + 1_000));
    let views = format!("{pending:?}{outgoing:?}");
    assert!(
        !views.contains("first text"),
        "no text once answered: {views}"
    );
}

/// A resubmit replays only the same write: same caller, target and digest.
pub(crate) async fn replay_needs_the_same_caller_target_and_content(store: &mut dyn OutboxStorage) {
    let write = item(3, "posted", MARK);
    store.insert(&write, MARK - 1_000).await.unwrap();
    let unanswered_again = store.insert(&write, MARK - 500).await.unwrap();
    store.mark_sent(&ids(&[&write]), MARK).await.unwrap();
    store
        .record_outcome(
            &write.request,
            &OutboxWriteOutcome::from_accepted(&write.payload, answer()).unwrap(),
            MARK + 1_000,
        )
        .await
        .unwrap();
    let mut other_body = write.clone();
    other_body.payload = post(write.request.as_str(), 60_001, "edited");
    let mut other_workspace = write.clone();
    other_workspace.payload = post(write.request.as_str(), 60_003, "posted");
    let mut other_caller = write.clone();
    other_caller.caller = caller(2);

    assert_eq!(
        unanswered_again,
        OutboxInsert::AlreadyStored(OutboxRequestStatus::InOutbox {
            flush_at_ms: write.flush_at_ms
        })
    );
    assert_eq!(
        store.insert(&write, MARK + 2_000).await.unwrap(),
        OutboxInsert::AlreadyStored(OutboxRequestStatus::Answered(answer()))
    );
    for conflicting in [&other_body, &other_workspace, &other_caller] {
        assert_eq!(
            store.insert(conflicting, MARK + 2_000).await.unwrap(),
            OutboxInsert::Refused(LocalOutboxRefusal::RequestIdConflict)
        );
    }
}

/// An unanswered send may be in central. A frame that never left is unsent.
pub(crate) async fn returned_writes(store: &mut dyn OutboxStorage) {
    let lost = item(4, "lost answer", MARK);
    let not_transmitted = item(5, "did not leave", MARK);
    let refused = item(6, "refused", MARK);
    for write in [&lost, &not_transmitted, &refused] {
        store.insert(write, MARK - 1_000).await.unwrap();
    }
    store
        .mark_sent(&ids(&[&lost, &not_transmitted, &refused]), MARK)
        .await
        .unwrap();

    store
        .return_unanswered(&ids(&[&lost]), MARK + 1_000)
        .await
        .unwrap()
        .expect_clean();
    store
        .return_not_transmitted(&not_transmitted.request, MARK + 1_000)
        .await
        .unwrap();
    store
        .record_outcome(
            &refused.request,
            &OutboxWriteOutcome::from_refusal(
                &refused.payload,
                OutboxRefusal::Local(LocalOutboxRefusal::RequestIdConflict),
            )
            .unwrap(),
            MARK + 1_000,
        )
        .await
        .unwrap();
    let pending = store.pending_for(&lost.caller).await.unwrap();

    assert!(
        matches!(&pending[0].state, PendingWriteState::SentAnswerLost { body } if body.as_str() == "lost answer")
    );
    assert!(
        matches!(&pending[1].state, PendingWriteState::Unsent { body } if body.as_str() == "did not leave")
    );
    assert_eq!(pending.len(), 2, "a refused write is not pending");
    assert_eq!(store.waiting().await.unwrap().expect_clean().len(), 2);
    assert_eq!(
        store
            .request_status(&refused.caller, &refused.request)
            .await
            .unwrap(),
        OutboxRequestStatus::Refused(OutboxRefusal::Local(LocalOutboxRefusal::RequestIdConflict))
    );
}

/// Ended writes are pruned 60 days after they ended, not a millisecond sooner.
pub(crate) async fn retention_prune(store: &mut dyn OutboxStorage) {
    let write = item(7, "old", MARK);
    let waiting = item(8, "still waiting", MARK);
    store.insert(&write, MARK - 1_000).await.unwrap();
    store.insert(&waiting, MARK - 1_000).await.unwrap();
    store.mark_sent(&ids(&[&write]), MARK).await.unwrap();
    store
        .record_outcome(
            &write.request,
            &OutboxWriteOutcome::from_accepted(&write.payload, answer()).unwrap(),
            MARK,
        )
        .await
        .unwrap();

    let early = store
        .delete_ended_before_retention(MARK + SIXTY_DAYS_MS - 1)
        .await
        .unwrap()
        .expect_clean();
    let due = store
        .delete_ended_before_retention(MARK + SIXTY_DAYS_MS)
        .await
        .unwrap()
        .expect_clean();

    assert_eq!((early, due), (0, 1));
    assert_eq!(
        store
            .request_status(&write.caller, &write.request)
            .await
            .unwrap(),
        OutboxRequestStatus::NotFound
    );
    assert!(matches!(
        store
            .request_status(&waiting.caller, &waiting.request)
            .await
            .unwrap(),
        OutboxRequestStatus::InOutbox { .. }
    ));
}

/// Out-of-order transitions and mismatched ids are refused; another caller
/// sees nothing.
pub(crate) async fn refusals_and_isolation(store: &mut dyn OutboxStorage) {
    let write = item(9, "mine", MARK);
    let mut mismatched = item(10, "x", MARK);
    mismatched.request = uuid_v7(11).parse().unwrap();
    store.insert(&write, MARK - 1_000).await.unwrap();

    let early_outcome = store
        .record_outcome(
            &write.request,
            &OutboxWriteOutcome::from_accepted(&write.payload, answer()).unwrap(),
            MARK,
        )
        .await;
    store.mark_sent(&ids(&[&write]), MARK).await.unwrap();
    let sent_twice = store.mark_sent(&ids(&[&write]), MARK).await;
    let mismatch = store.insert(&mismatched, MARK).await;

    assert!(matches!(
        early_outcome,
        Err(OutboxStoreError::UnexpectedState { .. })
    ));
    assert!(matches!(
        sent_twice,
        Err(OutboxStoreError::UnexpectedState { .. })
    ));
    assert!(matches!(
        mismatch,
        Err(OutboxStoreError::RequestIdMismatch { .. })
    ));
    assert_eq!(
        store
            .request_status(&caller(2), &write.request)
            .await
            .unwrap(),
        OutboxRequestStatus::NotFound
    );
    assert!(store.pending_for(&caller(2)).await.unwrap().is_empty());
    assert!(store.outgoing_for(&caller(2), 10).await.unwrap().is_empty());
}

/// Writes stored at the same millisecond order by request id, as SQLite
/// does, whatever order they arrived in (step-8 Verifier's probe).
pub(crate) async fn same_millisecond_writes_order_by_request_id(store: &mut dyn OutboxStorage) {
    let higher = item(41, "higher id first", MARK);
    let lower = item(40, "lower id second", MARK);
    store.insert(&higher, MARK - 1_000).await.unwrap();
    store.insert(&lower, MARK - 1_000).await.unwrap();

    let pending = store.pending_for(&higher.caller).await.unwrap();
    let claimed = store
        .claim_next_batch(MARK, 64, MARK, MARK, &BTreeSet::new())
        .await
        .unwrap()
        .expect_clean()
        .writes;

    assert_eq!(
        pending
            .iter()
            .map(|write| write.request_id.clone())
            .collect::<Vec<_>>(),
        ids(&[&lower, &higher])
    );
    assert_eq!(
        claimed
            .iter()
            .map(|write| write.request.clone())
            .collect::<Vec<_>>(),
        ids(&[&lower, &higher])
    );
}

/// A claim takes only writes due by its mark, oldest first, at most `limit`,
/// and they are sent; the earliest waiting mark follows what is left.
pub(crate) async fn claim_takes_due_writes_oldest_first_up_to_the_limit(
    store: &mut dyn OutboxStorage,
) {
    let first = item(42, "first", MARK);
    let second = item(43, "second", MARK);
    let third = item(44, "third", MARK);
    let later = item(45, "next mark", MARK + 60_000);
    for (offset, write) in [&first, &second, &third, &later].into_iter().enumerate() {
        let stored_at = MARK - 10_000 + i64::try_from(offset).unwrap();
        store.insert(write, stored_at).await.unwrap();
    }
    let earliest_before = store.earliest_waiting().await.unwrap().expect_clean();

    let claimed = store
        .claim_next_batch(MARK, 2, MARK, MARK, &BTreeSet::new())
        .await
        .unwrap()
        .expect_clean()
        .writes;
    let earliest_after = store.earliest_waiting().await.unwrap().expect_clean();
    let rest = store
        .claim_next_batch(MARK, 64, MARK, MARK, &BTreeSet::new())
        .await
        .unwrap()
        .expect_clean()
        .writes;

    assert_eq!(earliest_before, Some(MARK));
    assert_eq!(
        claimed
            .iter()
            .map(|write| write.request.clone())
            .collect::<Vec<_>>(),
        ids(&[&first, &second])
    );
    assert_eq!(claimed[0].payload, first.payload.clone());
    assert_eq!(
        store
            .request_status(&first.caller, &first.request)
            .await
            .unwrap(),
        OutboxRequestStatus::Sent
    );
    assert_eq!(earliest_after, Some(MARK), "the third is still due");
    assert_eq!(
        rest.iter()
            .map(|write| write.request.clone())
            .collect::<Vec<_>>(),
        ids(&[&third]),
        "a write due on a later mark is not claimed early"
    );
    assert_eq!(
        store.earliest_waiting().await.unwrap().expect_clean(),
        Some(MARK + 60_000)
    );
}

async fn open() -> (tempfile::TempDir, MachineLocalOutbox) {
    let directory = tempfile::tempdir().unwrap();
    let store = MachineLocalStore::open(&directory.path().join(crate::MACHINE_LOCAL_DATABASE))
        .await
        .unwrap();
    (directory, MachineLocalOutbox::new(store))
}

macro_rules! sqlite_cases {
    ($module:ident; $($case:ident),+ $(,)?) => {
        mod $module {
            $(
                #[tokio::test]
                async fn $case() {
                    let (_directory, mut store) = super::open().await;
                    super::$case(&mut store).await;
                }
            )+
        }
    }
}

use deadline_cases::{
    a_direct_message_goes_out_with_its_creation_stamp_as_sent_at,
    a_sent_write_past_its_deadline_ends_instead_of_returning,
    an_overdue_write_is_never_claimed_and_ends_with_its_reason,
    replay_keeps_the_original_request_id_and_deadline,
};

sqlite_cases!(sqlite;
    lifecycle_and_views,
    replay_needs_the_same_caller_target_and_content,
    returned_writes,
    retention_prune,
    refusals_and_isolation,
    same_millisecond_writes_order_by_request_id,
    claim_takes_due_writes_oldest_first_up_to_the_limit,
    an_overdue_write_is_never_claimed_and_ends_with_its_reason,
    a_sent_write_past_its_deadline_ends_instead_of_returning,
    a_direct_message_goes_out_with_its_creation_stamp_as_sent_at,
    replay_keeps_the_original_request_id_and_deadline,
);
