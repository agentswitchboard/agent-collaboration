//! `approvals/DEL-15` V13 and V15 across a real managed ACP restore on Mac A: the parent's run
//! G1 is closed while busy with a populated notice queue, then explicitly reopened and loaded
//! as G2 with a rotated `McpSessionAuth` bearer.
//!
//! - Closing G1 revokes its bearer at once: the old bearer is refused with HTTP 401 before any
//!   session proof is looked up, before and after the restore.
//! - While closed, a notice for the parent is `NotHere` and prompts nothing. Once reopened
//!   with no live run (asleep, messages/D13), a notice wakes it automatically as G2 with a
//!   rotated bearer without leaking G1's old RAM queue.
//! - G1's busy queue lived only in RAM: G2 is not told of anything G1 kept. A notice held at
//!   the Host port across the replacement reaches G2 alone, once.
//! - After the link redials, Central offers again only the request the parent has not read,
//!   never the read ones, and nothing is offered twice.
//! - Inside the Host's notice port, a notice that resolved busy G1 and is held there while G1
//!   is replaced by G2 is refused for G1 when it keeps, resolves G2 and is kept there: G2's
//!   own kept ids stay, G1's kept id never reaches G2, and G2 is prompted only at its own
//!   idle boundary.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Joined E2E cases fail at the unexpected boundary."
)]

use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationLoadRequest, ConversationOperationSettlement, ConversationReopenRequest,
    OperationId, ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess, SessionRef,
};
use provider_session_machines::session_lifecycle_machine::{ClosePhase, SessionLifecycle};
use serde_json::json;
use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery;
use workspace_ids::ApprovalRequestId;

use super::fixture::{TwoMacRemoteCreateStack, captured_tokens_for};
use super::parent_approval_probes::redial_mac_a;
use super::parent_approval_support::{
    ChildHolder, ToolAnswer, close_parent_session, coordination, notices_answered, parent_operator,
    parent_proof, wait_for_parent_operation,
};

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1a1";
const CLOSE_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1a2";
const LOAD_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1a3";
const REOPEN_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1a4";
const WAKE_REQUEST: &str = "019a0000-0000-7000-8000-00000000d1a5";

async fn reopen_parent(stack: &TwoMacRemoteCreateStack, target: &SessionRef) {
    let operation_id = OperationId::try_from(REOPEN_OPERATION.to_owned()).unwrap();
    stack
        .mac_a
        .supervisor
        .reopen(ConversationReopenRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: None,
            requested_by: parent_operator(),
            approver: parent_operator(),
        })
        .await
        .unwrap();
    let settlement = wait_for_parent_operation(stack, operation_id).await;
    assert!(
        matches!(&settlement, ConversationOperationSettlement::Reopened { target: reopened } if reopened == target),
        "{settlement:?}"
    );
}

/// The managed restore: the supervisor loads the stored session through `session/load`.
async fn restore_run(stack: &TwoMacRemoteCreateStack, target: &SessionRef) {
    let operation_id = OperationId::try_from(LOAD_OPERATION.to_owned()).unwrap();
    stack
        .mac_a
        .supervisor
        .load(ConversationLoadRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(
                stack.mac_a.root.path().to_string_lossy().into_owned(),
            )
            .unwrap(),
            requested_by: parent_operator(),
            approver: parent_operator(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WorkspaceWrite,
            },
        })
        .await
        .unwrap();
    let settlement = wait_for_parent_operation(stack, operation_id).await;
    assert!(
        matches!(&settlement, ConversationOperationSettlement::Loaded { target: loaded, .. } if loaded == target),
        "{settlement:?}"
    );
}

/// Closes G1 while its busy turn ends (`end_turn`) as the cancelled prompt the close waits
/// for. The close begins first.
async fn close_busy_run(
    stack: &TwoMacRemoteCreateStack,
    target: &SessionRef,
    end_turn: impl std::future::Future<Output = ()>,
) {
    let (_, mut snapshots, _) = stack
        .mac_a
        .supervisor
        .session_snapshots_for_id(target.session_id.clone())
        .find(|(session, _, _)| session == target)
        .unwrap();
    let ending_turn = async {
        // Central must authorize Close before G1 can start cancelling its turn.
        snapshots
            .wait_for(|snapshot| {
                matches!(
                    snapshot.lifecycle,
                    SessionLifecycle::Closing {
                        phase: ClosePhase::EndingTurn,
                        ..
                    }
                )
            })
            .await
            .unwrap();
        end_turn.await;
    };
    tokio::join!(
        close_parent_session(stack, target, CLOSE_OPERATION),
        ending_turn
    );
}

/// A notice resolves busy G1 and is held inside the Host port before it keeps; G1 is
/// replaced by G2, busy on its own turn and, when `g2_keeps_its_own`, keeping one more.
async fn a_g1_keep_racing_the_replacement(g2_keeps_its_own: bool) {
    // Arrange: G1 is busy on its first notice's turn and keeps a second.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, _, _) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let local = String::from(parent.session_id.clone());
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let g1_first = holder.raise(&child, 1).await;
    let g1_turn = tap.next().await;
    notices_answered(&stack, 1).await;
    let g1_kept = holder.raise(&child, 2).await;
    notices_answered(&stack, 2).await;
    let keeping = &stack.mac_a.notice_pauses.before_retain;
    keeping.hold_next();
    let racing = holder.raise(&child, 3).await;
    assert_eq!(keeping.until_held().await, vec![racing.clone()]);

    // Act: G1 is replaced by G2 while the notice holds G1's snapshot.
    close_busy_run(&stack, &parent, g1_turn.release()).await;
    reopen_parent(&stack, &parent).await;
    restore_run(&stack, &parent).await;
    let g2_first = holder.raise(&child, 4).await;
    let g2_turn = tap.next().await;
    assert!(g2_turn.text.contains(g2_first.as_str()), "{}", g2_turn.text);
    notices_answered(&stack, 3).await;
    let mut expected = Vec::new();
    if g2_keeps_its_own {
        expected.push(holder.raise(&child, 5).await);
        notices_answered(&stack, 4).await;
    }
    keeping.release();
    notices_answered(&stack, if g2_keeps_its_own { 5 } else { 4 }).await;
    expected.push(racing.clone());

    // Assert: the keep for G1 was refused under the queue lock and the notice resolved busy G2
    // and reached the keep again, before it was acknowledged.
    let racing_keeps = keeping
        .arrivals()
        .iter()
        .filter(|ids| ids.contains(&racing))
        .count();
    assert_eq!(racing_keeps, 2, "{:?}", keeping.arrivals());
    // Assert: the racing notice was kept without acknowledging delivery, and nothing woke G2 mid-turn.
    let answers = stack.mac_a.notice_hold.host_answers();
    assert!(
        answers.contains(&(racing.clone(), ApprovalNoticeDelivery::Kept)),
        "{answers:?}"
    );
    assert!(tap.none_waiting().await, "a prompt fired off G2's boundary");

    // Assert: G2's idle boundary drains exactly its own kept ids and the re-resolved notice,
    // in arrival order; G1's kept id and first notice never reach it.
    g2_turn.release().await;
    let batch = tap.next().await;
    assert_eq!(batch.session_id, local);
    let positions: Vec<usize> = expected
        .iter()
        .map(|id| {
            batch
                .text
                .find(id.as_str())
                .unwrap_or_else(|| panic!("{id} missing: {}", batch.text))
        })
        .collect();
    assert!(positions.is_sorted(), "{}", batch.text);
    for absent in [&g1_kept, &g1_first, &g2_first] {
        assert!(!batch.text.contains(absent.as_str()), "{}", batch.text);
    }
    batch.release().await;
    assert!(tap.none_waiting().await, "G2 was prompted twice");

    drop(holder);
    stack.close().await;
}

#[tokio::test]
async fn a_g1_keep_racing_the_replacement_joins_g2s_own_queue_without_g1s_ids() {
    a_g1_keep_racing_the_replacement(true).await;
}

#[tokio::test]
async fn a_g1_keep_racing_the_replacement_starts_g2s_queue_without_g1s_ids() {
    a_g1_keep_racing_the_replacement(false).await;
}

#[tokio::test]
async fn a_restored_parent_gets_a_rotated_bearer_and_is_offered_again_only_what_it_has_not_read() {
    // Arrange: G1 is busy on its first notice's turn, keeping a second; the parent has read
    // the first in Central. A third notice waits at the Host port.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, parent_central, first_bearer) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let local = String::from(parent.session_id.clone());
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let read = holder.raise(&child, 1).await;
    let busy_turn = tap.next().await;
    notices_answered(&stack, 1).await;
    let kept = holder.raise(&child, 2).await;
    notices_answered(&stack, 2).await;
    let viewed = coordination(
        &stack,
        Some(&first_bearer),
        "approval_read",
        json!({"requestId": read}),
    )
    .await;
    assert_eq!(viewed.returned()["kind"], "request");
    let hold = &stack.mac_a.notice_hold;
    hold.close();
    let held = holder.raise(&child, 3).await;
    hold.until_arrived(3).await;

    // Act: G1 is closed while busy, destroying its populated queue.
    close_busy_run(&stack, &parent, busy_turn.release()).await;

    // Assert (V13): the closed run's bearer is refused before any proof is looked up.
    let lookups = stack.mac_a.proof_lookups.lookups();
    let revoked = coordination(&stack, Some(&first_bearer), "approval_list", json!({})).await;
    assert!(matches!(revoked, ToolAnswer::Http(401)), "{revoked:?}");
    assert_eq!(stack.mac_a.proof_lookups.lookups(), lookups);

    // Assert (V15, messages/D13): while closed, a notice for the parent is NotHere and prompts
    // nothing (using a separate composite port without the case's NoticeHold).
    let registered = stack
        .mac_a
        .credentials
        .lock()
        .await
        .lookup_session_credential_by_central_id(&parent_central)
        .await
        .unwrap();
    assert!(registered.is_some(), "the parent's credential is gone");
    let host_port = stack.mac_a.composite_notice_port_without_hold();
    let closed = host_port
        .deliver_notice(parent_central.clone(), kept.clone())
        .await;
    assert_eq!(closed, ApprovalNoticeDelivery::NotHere);
    assert!(tap.none_waiting().await, "a closed parent was prompted");

    // Reopen restores the registered parent to Open without loading a run (asleep, D13).
    reopen_parent(&stack, &parent).await;

    // Act (T-0257): offering a fresh request (distinct from `kept`, which lay in G1's old RAM
    // queue) to the reopened, unloaded parent keeps it and wakes G2 automatically with a
    // rotated bearer, without leaking G1's old queue.
    let wake_request = ApprovalRequestId::try_from(WAKE_REQUEST.to_owned()).unwrap();
    assert_ne!(wake_request, kept);
    let woken = host_port
        .deliver_notice(parent_central.clone(), wake_request.clone())
        .await;
    assert_eq!(woken, ApprovalNoticeDelivery::Kept);
    let woke_prompt = tap.next().await;
    assert_eq!(woke_prompt.session_id, local);
    assert!(
        woke_prompt.text.contains(wake_request.as_str()),
        "{}",
        woke_prompt.text
    );
    assert!(
        !woke_prompt.text.contains(kept.as_str()),
        "G1's old queue leaked into G2: {}",
        woke_prompt.text
    );
    assert!(
        !woke_prompt.text.contains(read.as_str()),
        "{}",
        woke_prompt.text
    );
    woke_prompt.release().await;
    let bearers = captured_tokens_for(&stack.mac_a.capture_path, &local);
    assert_eq!(
        bearers.len(),
        2,
        "one bearer at creation, one at the wake restore"
    );
    let second_bearer = bearers[1].clone();
    assert_ne!(second_bearer, first_bearer);

    // Assert (V15): nothing extra from G1's old RAM queue followed the wake.
    assert!(tap.none_waiting().await, "G2 was told twice");

    // Assert (V13): the rotated bearer answers as the parent; the old one is still refused.
    let page = coordination(&stack, Some(&second_bearer), "approval_list", json!({})).await;
    assert_eq!(page.returned()["items"].as_array().unwrap().len(), 3);
    let still_revoked = coordination(&stack, Some(&first_bearer), "approval_list", json!({})).await;
    assert!(
        matches!(still_revoked, ToolAnswer::Http(401)),
        "{still_revoked:?}"
    );
    assert_eq!(stack.mac_a.proof_lookups.lookups(), lookups + 1);

    // Act / Assert (V15): the notice held across the replacement reaches G2 alone, once.
    hold.release();
    notices_answered(&stack, 3).await;
    let on_g2 = tap.next().await;
    assert_eq!(on_g2.session_id, local);
    assert!(on_g2.text.contains(held.as_str()), "{}", on_g2.text);
    on_g2.release().await;
    assert!(
        tap.none_waiting().await,
        "the held notice was delivered twice"
    );
    let viewed = coordination(
        &stack,
        Some(&second_bearer),
        "approval_read",
        json!({"requestId": held}),
    )
    .await;
    assert_eq!(viewed.returned()["kind"], "request");

    // Act: the link redials, as after a network loss.
    redial_mac_a(&stack).await;
    notices_answered(&stack, 4).await;

    // Assert (V15, R52): only the unread request is offered again, and only once.
    let offered = tap.next().await;
    assert_eq!(offered.session_id, local);
    assert!(offered.text.contains(kept.as_str()), "{}", offered.text);
    for excluded in [&read, &held, &wake_request] {
        assert!(
            !offered.text.contains(excluded.as_str()),
            "{}",
            offered.text
        );
    }
    offered.release().await;
    assert!(tap.none_waiting().await, "an offer was repeated");

    drop(holder);
    stack.close().await;
}
