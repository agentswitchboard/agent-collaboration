//! `approvals/DEL-15` V15 (R53) drain retries and definite endings through the real path:
//! Central's notices reach a busy parent on Mac A through its real link and notice lane, and
//! the Host's queue watcher submits each batch on the parent's exact run. The Host's pauses
//! hold the watcher between taking a batch and submitting it; the settlement each real
//! submission produced is read from the Host itself.
//!
//! A full 64-id batch handed back by a run that turned busy merges with a later arrival into
//! one retry naming the same 64 ids and saying more arrived, accepted once. A submission that
//! fails with no effect (the session's stored record cannot be read) settles `Definite`: the
//! batch is cleared, nothing is prompted again, and Central still holds the request unread.
#![expect(
    clippy::unwrap_used,
    reason = "Joined E2E store helpers fail at the unexpected boundary."
)]

use provider_session_machines::approval_notice_queue::DrainSettlement;
use serde_json::{Value, json};
use sqlx::{Connection as _, SqliteConnection};
use workspace_ids::ApprovalRequestId;

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_support::{
    ChildHolder, central_rows, coordination, notices_answered, parent_proof, text,
};

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d181";
const MORE_ARRIVED: &str = "More arrived than are listed here.";
const PAGE_HINT: &str = "following Page.next until it is null";

#[tokio::test]
async fn a_full_batch_handed_back_by_a_busy_run_is_retried_once_with_the_overflow() {
    // Arrange: a live parent, busy on its first notice's turn, keeps 64 more notices.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let pauses = &stack.mac_a.notice_pauses;
    let (parent, _, bearer) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let first = holder.raise(&child, 1).await;
    let first_turn = tap.next().await;
    assert!(first_turn.text.contains(first.as_str()));
    notices_answered(&stack, 1).await;
    let mut kept: Vec<ApprovalRequestId> = Vec::new();
    for ordinal in 2..=65_u16 {
        kept.push(holder.raise(&child, ordinal).await);
        notices_answered(&stack, u64::from(ordinal)).await;
    }

    // Act: the watcher takes the full 64-id batch and is held before submitting; a direct
    // notice finds the run idle and starts its own turn, and one more arrives while it runs.
    pauses.before_drain_submits.hold_next();
    first_turn.release().await;
    assert_eq!(pauses.before_drain_submits.until_held().await, kept);
    // The first turn's send can still hold the binding after the run looks idle; a notice
    // raised under that hold would join the held batch instead of starting a turn.
    stack
        .mac_a
        .supervisor
        .wait_until_no_send_holds(&parent)
        .await;
    let direct = holder.raise(&child, 66).await;
    let direct_turn = tap.next().await;
    assert!(
        direct_turn.text.contains(direct.as_str()),
        "{}",
        direct_turn.text
    );
    notices_answered(&stack, 66).await;
    let arrived = holder.raise(&child, 67).await;
    notices_answered(&stack, 67).await;
    pauses.before_drain_settles.hold_next();
    pauses.before_drain_submits.release();
    assert_eq!(pauses.before_drain_settles.until_held().await, kept);
    pauses.before_drain_settles.release();
    assert_eq!(
        pauses.settlements(),
        vec![(kept.clone(), DrainSettlement::BusyRace)]
    );

    // Act: the direct turn ends; the next idle boundary retries the merged batch.
    direct_turn.release().await;
    let retry = tap.next().await;

    // Assert: the retry names the same 64 ids in order, not the 65th, and says more arrived.
    let positions: Vec<usize> = kept
        .iter()
        .map(|id| {
            retry
                .text
                .find(id.as_str())
                .unwrap_or_else(|| panic!("{id}"))
        })
        .collect();
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "{}",
        retry.text
    );
    assert!(!retry.text.contains(arrived.as_str()), "{}", retry.text);
    assert!(retry.text.contains(MORE_ARRIVED), "{}", retry.text);
    assert!(retry.text.contains(PAGE_HINT), "{}", retry.text);
    retry.release().await;
    assert!(tap.none_waiting().await, "a second retry followed");
    pauses.assert_handed_back_then_accepted(&kept, &kept);
    // The overflowed arrival is still Central's, readable by the parent.
    let read = coordination(
        &stack,
        Some(&bearer),
        "approval_read",
        json!({"requestId": arrived}),
    )
    .await;
    assert_eq!(read.returned()["kind"], "request", "{read:?}");

    drop(holder);
    stack.close().await;
}

/// Makes the parent's stored session record unreadable (one of its JSON columns no longer
/// decodes), answering the value to put back.
async fn break_session_record(stack: &TwoMacRemoteCreateStack, session: &str) -> String {
    let mut store = store_connection(stack).await;
    let original: String = sqlx::query_scalar(
        "SELECT requested_policy_json FROM provider_session_records WHERE target_session_id=?",
    )
    .bind(session)
    .fetch_one(&mut store)
    .await
    .unwrap();
    set_requested_policy(&mut store, session, "{").await;
    original
}

async fn store_connection(stack: &TwoMacRemoteCreateStack) -> SqliteConnection {
    let path = stack.mac_a.root.path().join("provider.sqlite");
    SqliteConnection::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap()
}

async fn set_requested_policy(store: &mut SqliteConnection, session: &str, value: &str) {
    let updated = sqlx::query(
        "UPDATE provider_session_records SET requested_policy_json=? WHERE target_session_id=?",
    )
    .bind(value)
    .bind(session)
    .execute(store)
    .await
    .unwrap();
    assert_eq!(updated.rows_affected(), 1);
}

#[tokio::test]
async fn a_drain_refused_with_no_effect_settles_definite_and_central_keeps_the_request() {
    // Arrange: a live parent, busy on its first notice's turn, keeps a second notice.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let pauses = &stack.mac_a.notice_pauses;
    let (parent, parent_central, bearer) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let session = String::from(parent.session_id.clone());
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let first = holder.raise(&child, 1).await;
    let first_turn = tap.next().await;
    assert!(first_turn.text.contains(first.as_str()));
    notices_answered(&stack, 1).await;
    let kept = holder.raise(&child, 2).await;
    notices_answered(&stack, 2).await;

    // Act: the watcher takes the batch and is held; the session's stored record becomes
    // unreadable, so the submission fails before anything reaches the run.
    pauses.before_drain_submits.hold_next();
    first_turn.release().await;
    assert_eq!(
        pauses.before_drain_submits.until_held().await,
        vec![kept.clone()]
    );
    let original = break_session_record(&stack, &session).await;
    pauses.before_drain_settles.hold_next();
    pauses.before_drain_submits.release();
    assert_eq!(
        pauses.before_drain_settles.until_held().await,
        vec![kept.clone()]
    );
    set_requested_policy(&mut store_connection(&stack).await, &session, &original).await;
    pauses.before_drain_settles.release();

    // Assert: settled definite; the batch is cleared and nothing prompts the parent again.
    assert_eq!(
        pauses.settlements(),
        vec![(vec![kept.clone()], DrainSettlement::Definite)]
    );
    assert!(
        tap.none_waiting().await,
        "a cleared batch was prompted again"
    );

    // Assert: Central still holds the request, unread and waiting, for `approval_list`.
    let unread = central_rows(
        &stack,
        "SELECT CASE WHEN first_read_at IS NULL THEN 'unread' ELSE 'read' END \
         FROM approval_request_destinations WHERE session_id=? AND request_id=?",
        &[parent_central.as_str(), kept.as_str()],
    )
    .await;
    assert_eq!(unread, vec![vec![text("unread")]]);
    let page = coordination(&stack, Some(&bearer), "approval_list", json!({})).await;
    let listed: Vec<&Value> = page.returned()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["requestId"])
        .collect();
    assert!(listed.contains(&&json!(kept.as_str())), "{listed:?}");

    drop(holder);
    stack.close().await;
}
