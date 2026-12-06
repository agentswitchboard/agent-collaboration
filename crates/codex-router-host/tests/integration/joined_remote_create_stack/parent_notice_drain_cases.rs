//! `approvals/DEL-15` V15 (R53) drain settlements through the real path: Central's notices
//! reach a busy parent on Mac A through its real link, notice lane and the Host's notice port,
//! and the queue's watcher submits each batch on the parent's exact run. The Host's pauses hold
//! the watcher between taking a batch and submitting it, so the run's state can move there; the
//! settlement each real submission produced is read from the Host itself.
//!
//! A run that turns busy before the batch is submitted hands the batch back (`BusyRace`), and
//! it merges with a notice that arrived meanwhile into the next batch, taken ids first. A run
//! closed under its drain settles it `Terminal`, and nothing more is prompted.

use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationOperationWaitRequest, OperationId, PositiveSeconds,
    ProviderIdentity, SessionId, SessionRef,
};
use provider_session_machines::approval_notice_queue::DrainSettlement;

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_support::{ChildHolder, notices_answered, parent_proof};

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d171";
const CLOSE_OPERATION: &str = "019a0000-0000-7000-8000-00000000d172";

#[tokio::test]
async fn a_run_busy_again_before_the_drain_hands_the_batch_back_to_merge_with_a_new_arrival() {
    // Arrange: a live parent, busy on its first notice's turn, keeps a second notice.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let pauses = &stack.mac_a.notice_pauses;
    let (parent, _, _) = stack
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
    let kept = holder.raise(&child, 2).await;
    notices_answered(&stack, 2).await;

    // Act: at the idle boundary the watcher takes the kept batch and is held before it
    // submits; meanwhile a third notice finds the run idle and starts its own turn.
    pauses.before_drain_submits.hold_next();
    first_turn.release().await;
    assert_eq!(
        pauses.before_drain_submits.until_held().await,
        vec![kept.clone()]
    );
    // The first turn's send can still hold the binding after the run looks idle; a notice
    // raised under that hold would join the held batch instead of starting a turn.
    stack
        .mac_a
        .supervisor
        .wait_until_no_send_holds(&parent)
        .await;
    let direct = holder.raise(&child, 3).await;
    let direct_turn = tap.next().await;
    assert!(
        direct_turn.text.contains(direct.as_str()),
        "{}",
        direct_turn.text
    );
    notices_answered(&stack, 3).await;
    // A fourth notice arrives while the run is busy on that turn and the batch is out.
    let arrived = holder.raise(&child, 4).await;
    notices_answered(&stack, 4).await;
    pauses.before_drain_settles.hold_next();
    pauses.before_drain_submits.release();
    assert_eq!(
        pauses.before_drain_settles.until_held().await,
        vec![kept.clone()]
    );
    pauses.before_drain_settles.release();

    // Assert: the busy run refused the batch, which went back to the queue.
    assert_eq!(
        pauses.settlements(),
        vec![(vec![kept.clone()], DrainSettlement::BusyRace)]
    );

    // Act: the direct turn ends; the next idle boundary drains the merged batch.
    direct_turn.release().await;
    let merged = tap.next().await;

    // Assert: one prompt names the handed-back id, then the new arrival, each once.
    let kept_at = merged.text.find(kept.as_str()).unwrap();
    let arrived_at = merged.text.find(arrived.as_str()).unwrap();
    assert!(kept_at < arrived_at, "{}", merged.text);
    assert!(!merged.text.contains(direct.as_str()), "{}", merged.text);
    merged.release().await;
    assert!(
        tap.none_waiting().await,
        "a second prompt followed the merge"
    );
    let merged_batch = [kept.clone(), arrived];
    pauses.assert_handed_back_then_accepted(std::slice::from_ref(&kept), &merged_batch);

    drop(holder);
    stack.close().await;
}

#[tokio::test]
async fn a_run_closed_under_its_drain_settles_it_terminal_and_prompts_nothing() {
    // Arrange: a live parent, busy on its first notice's turn, keeps a second notice.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let pauses = &stack.mac_a.notice_pauses;
    let (parent, _, _) = stack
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
    let kept = holder.raise(&child, 2).await;
    notices_answered(&stack, 2).await;

    // Act: the watcher takes the batch at the idle boundary and is held before submitting;
    // the parent's run is closed there.
    pauses.before_drain_submits.hold_next();
    first_turn.release().await;
    assert_eq!(
        pauses.before_drain_submits.until_held().await,
        vec![kept.clone()]
    );
    let caller = ProviderIdentity::Session(SessionRef {
        endpoint: stack.mac_a.endpoint.clone(),
        session_id: SessionId::try_from("owner-bootstrap".to_owned()).unwrap(),
    });
    let close = OperationId::try_from(CLOSE_OPERATION.to_owned()).unwrap();
    stack
        .mac_a
        .supervisor
        .close(ConversationCloseRequest {
            operation_id: close.clone(),
            target: parent,
            generation: None,
            requested_by: caller.clone(),
            approver: caller,
        })
        .await
        .unwrap();
    stack
        .mac_a
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: close,
            timeout_seconds: PositiveSeconds::try_from(15).unwrap(),
        })
        .await
        .unwrap();
    pauses.before_drain_settles.hold_next();
    pauses.before_drain_submits.release();
    assert_eq!(
        pauses.before_drain_settles.until_held().await,
        vec![kept.clone()]
    );
    pauses.before_drain_settles.release();

    // Assert: the closed run's drain settled terminal, and no provider was prompted.
    assert_eq!(
        pauses.settlements(),
        vec![(vec![kept], DrainSettlement::Terminal)]
    );
    assert!(tap.none_waiting().await, "a closed run was prompted");

    drop(holder);
    stack.close().await;
}
