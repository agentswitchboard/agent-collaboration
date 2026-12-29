//! T-0257 (P0) joined E2E proofs (real Tokio Central, real machine link, real Hop 1 MCP, real
//! ACP peer, real composite notice port over `Weak` provider store):
//! - Proof #2: sleeping open parent wakes, receives one prompt, reads & allows, unblocks helper;
//!   also with a load slower than Central's 5 s `TYPED_LINK_CALL_TIMEOUT` on the injected clock.
//! - Proof #3: eight notices while loading trigger one load and one prompt with all eight ids.
//! - Proof #4: closed and archived parents are never loaded; live terminal takes it without
//!   loading; terminal closing during wait lets the next retry load.
//! - Proof #6: closing during load drops with a warning log naming the request id; replacing
//!   the run right after load hands the batch to the replacement run.
//! - Proof #8: after a Router restart, reconnecting Central offers unread approval and wakes
//!   the sleeping parent.

use std::sync::Arc;
use std::time::Duration;

use approval_request_protocol::{HolderEnding, OfferedOptionId, PrivateEnding};
use codex_router_host::LiveSessionOwnership;
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationLoadRequest, ConversationOperationSettlement, ConversationReopenRequest,
    OperationId, ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess, SessionRef,
};
use router_clock::RuntimeClock as _;
use serde_json::json;
use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery;
use workspace_ids::ApprovalRequestId;

use super::fixture::{
    TwoMacRemoteCreateStack, captured_tokens_for, clear_claude_peers, seed_writable_claude_peer,
};
use super::parent_approval_probes::{LogCapture, wait_for_active_wait_since};
use super::parent_approval_support::{
    ChildHolder, close_parent_session, coordination, notices_answered, parent_operator,
    parent_proof, wait_for_parent_operation,
};

const PARENT_OP: &str = "019a0000-0000-7000-8000-00000000d251";
const CLOSE_OP_1: &str = "019a0000-0000-7000-8000-00000000d252";
const REOPEN_OP_1: &str = "019a0000-0000-7000-8000-00000000d253";
const CLOSE_OP_2: &str = "019a0000-0000-7000-8000-00000000d254";
const REOPEN_OP_2: &str = "019a0000-0000-7000-8000-00000000d255";
const LOAD_OP: &str = "019a0000-0000-7000-8000-00000000d256";
const DECIDE_OP: &str = "019a0000-0000-7000-8000-00000000d257";

async fn try_reopen_parent(
    stack: &TwoMacRemoteCreateStack,
    target: &SessionRef,
    op: &str,
) -> Result<(), String> {
    let operation_id = OperationId::try_from(op.to_owned()).map_err(|err| format!("{err:?}"))?;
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
        .map_err(|err| format!("{err:?}"))?;
    let settlement = wait_for_parent_operation(stack, operation_id).await;
    assert!(
        matches!(&settlement, ConversationOperationSettlement::Reopened { target: reopened } if reopened == target),
        "{settlement:?}"
    );
    Ok(())
}

async fn reopen_parent(stack: &TwoMacRemoteCreateStack, target: &SessionRef, op: &str) {
    assert_eq!(try_reopen_parent(stack, target, op).await, Ok(()));
}

async fn try_restore_parent(
    stack: &TwoMacRemoteCreateStack,
    target: &SessionRef,
    op: &str,
) -> Result<(), String> {
    let operation_id = OperationId::try_from(op.to_owned()).map_err(|err| format!("{err:?}"))?;
    let working_directory =
        ProviderWorkingDirectory::try_from(stack.mac_a.root.path().to_string_lossy().into_owned())
            .map_err(|err| format!("{err:?}"))?;
    stack
        .mac_a
        .supervisor
        .load(ConversationLoadRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: None,
            working_directory,
            requested_by: parent_operator(),
            approver: parent_operator(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WorkspaceWrite,
            },
        })
        .await
        .map_err(|err| format!("{err:?}"))?;
    let settlement = wait_for_parent_operation(stack, operation_id).await;
    assert!(
        matches!(&settlement, ConversationOperationSettlement::Loaded { target: loaded, .. } if loaded == target),
        "{settlement:?}"
    );
    Ok(())
}

async fn restore_parent(stack: &TwoMacRemoteCreateStack, target: &SessionRef, op: &str) {
    assert_eq!(try_restore_parent(stack, target, op).await, Ok(()));
}

/// Puts a newly created parent on Mac A to sleep: live run closed, saved state reopened (Open).
pub(super) async fn sleeping_parent(
    stack: &TwoMacRemoteCreateStack,
) -> (
    SessionRef,
    String,
    ChildHolder,
    workspace_ids::CentralSessionId,
) {
    let (parent, _, _) = stack
        .mac_a
        .start_operator_session(
            PARENT_OP,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let local = String::from(parent.session_id.clone());
    let proof = parent_proof(stack, &parent).await;
    let mut holder = ChildHolder::open(stack).await;
    let child = holder.delegate_of(stack, &proof.central_session_id).await;
    close_parent_session(stack, &parent, CLOSE_OP_1).await;
    reopen_parent(stack, &parent, REOPEN_OP_1).await;
    (parent, local, holder, child)
}

async fn read_and_allow(
    stack: &TwoMacRemoteCreateStack,
    bearer: &str,
    holder: &mut ChildHolder,
    request: &ApprovalRequestId,
) -> approval_request_protocol::DeliverEndingRequest {
    let read = coordination(
        stack,
        Some(bearer),
        "approval_read",
        json!({"requestId": request}),
    )
    .await;
    assert_eq!(read.returned()["kind"], "request");
    let (decided, ending) = tokio::join!(
        coordination(
            stack,
            Some(bearer),
            "approval_decide",
            json!({
                "requestId": request,
                "operationId": DECIDE_OP,
                "answer": {"kind": "approval", "optionId": 1},
            }),
        ),
        holder.take_ending(),
    );
    assert_eq!(decided.returned()["kind"], "savedDecision");
    ending
}

#[tokio::test]
async fn an_unloaded_open_parent_is_woken_reads_allows_and_unblocks_its_helper() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, local, mut holder, child) = sleeping_parent(&stack).await;
    let proof = parent_proof(&stack, &parent).await;
    assert_eq!(
        captured_tokens_for(&stack.mac_a.capture_path, &local).len(),
        1
    );

    // Proof #1 baseline (main's behavior, wake: None): live-only delivery answers NotHere
    // for an open unloaded parent and prompts nothing.
    let creds_slot = Arc::new(std::sync::OnceLock::new());
    let _ = creds_slot.set(Arc::clone(&stack.mac_a.credentials));
    let live_only_port = stack
        .mac_a
        .supervisor
        .approval_notice_delivery_port_for_test(creds_slot);
    let probe_req: ApprovalRequestId = "019a0000-0000-7000-8000-00000000d260".parse().unwrap();
    assert_eq!(
        live_only_port
            .deliver_notice(proof.central_session_id, probe_req)
            .await,
        ApprovalNoticeDelivery::NotHere
    );
    assert!(tap.none_waiting().await);

    // Proof #2: helper raises while parent is asleep -> composite answers Kept at once, wakes
    // parent, delivers one prompt naming the request id.
    let request = holder.raise(&child, 1).await;
    notices_answered(&stack, 1).await;
    let prompt = tap.next().await;
    assert_eq!(prompt.session_id, local);
    assert!(prompt.text.contains(request.as_str()), "{}", prompt.text);
    prompt.release().await;
    assert!(tap.none_waiting().await, "parent was prompted twice");

    // Parent uses its restored bearer to read and allow; helper receives Allow ending.
    let bearers = captured_tokens_for(&stack.mac_a.capture_path, &local);
    assert_eq!(bearers.len(), 2);
    let ending = read_and_allow(&stack, &bearers[1], &mut holder, &request).await;
    assert_eq!(ending.request_id(), &request);
    assert!(
        matches!(
            ending.ending(),
            PrivateEnding::ProviderApproval {
                ending: HolderEnding::Decided { answer, .. }
            } if *answer == OfferedOptionId::new(1).unwrap()
        ),
        "{:?}",
        ending.ending()
    );

    drop(holder);
    stack.close().await;
}

#[tokio::test]
async fn a_load_slower_than_centrals_five_second_timeout_still_wakes_and_unblocks_the_helper() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (_parent, local, mut holder, child) = sleeping_parent(&stack).await;

    // Hold the wake right before load begins so it takes longer than Central's 5 s RPC timeout.
    stack.mac_a.notice_pauses.before_wake_load.hold_next();
    let request = holder.raise(&child, 1).await;
    // Central already received the Mac's Kept answer before the load even ran.
    notices_answered(&stack, 1).await;
    let _ = stack
        .mac_a
        .notice_pauses
        .before_wake_load
        .until_held()
        .await;

    // Advance the injected clock 6 s (past TYPED_LINK_CALL_TIMEOUT = 5 s), then finish load.
    stack.clock.advance(Duration::from_secs(6)).unwrap();
    stack.mac_a.notice_pauses.before_wake_load.release();

    let prompt = tap.next().await;
    assert_eq!(prompt.session_id, local);
    assert!(prompt.text.contains(request.as_str()), "{}", prompt.text);
    prompt.release().await;
    assert!(tap.none_waiting().await);

    let bearers = captured_tokens_for(&stack.mac_a.capture_path, &local);
    assert_eq!(bearers.len(), 2);
    let ending = read_and_allow(&stack, &bearers[1], &mut holder, &request).await;
    assert_eq!(ending.request_id(), &request);
    assert!(
        matches!(
            ending.ending(),
            PrivateEnding::ProviderApproval {
                ending: HolderEnding::Decided { .. }
            }
        ),
        "{:?}",
        ending.ending()
    );

    drop(holder);
    stack.close().await;
}

#[tokio::test]
async fn eight_notices_while_the_parent_loads_trigger_one_load_and_one_prompt_with_all_eight_ids() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (_parent, local, mut holder, child) = sleeping_parent(&stack).await;

    stack.mac_a.notice_pauses.before_wake_load.hold_next();
    let mut requests = vec![holder.raise(&child, 1).await];
    notices_answered(&stack, 1).await;
    let _ = stack
        .mac_a
        .notice_pauses
        .before_wake_load
        .until_held()
        .await;

    for ordinal in 2..=8_u16 {
        requests.push(holder.raise(&child, ordinal).await);
        notices_answered(&stack, u64::from(ordinal)).await;
    }

    stack.mac_a.notice_pauses.before_wake_load.release();
    let prompt = tap.next().await;
    assert_eq!(prompt.session_id, local);
    let positions: Vec<usize> = requests
        .iter()
        .map(|id| {
            prompt
                .text
                .find(id.as_str())
                .unwrap_or_else(|| panic!("{id} missing from wake batch prompt: {}", prompt.text))
        })
        .collect();
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "ids out of arrival order: {}",
        prompt.text
    );
    prompt.release().await;
    assert!(tap.none_waiting().await, "a second prompt followed");

    // Exactly one load occurred for all eight notices.
    assert_eq!(
        stack.mac_a.notice_pauses.before_wake_load.arrivals().len(),
        1
    );
    assert_eq!(
        captured_tokens_for(&stack.mac_a.capture_path, &local).len(),
        2
    );

    drop(holder);
    stack.close().await;
}

#[tokio::test]
async fn closed_archived_and_terminal_parents_follow_awake_first_and_wake_after_terminal_closes() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, parent_central, _) = stack
        .mac_a
        .start_operator_session(
            PARENT_OP,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let local = String::from(parent.session_id.clone());
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &parent_central).await;

    // 1. Closed parent: NotHere, nothing loaded.
    close_parent_session(&stack, &parent, CLOSE_OP_1).await;
    let closed_req: ApprovalRequestId = "019a0000-0000-7000-8000-00000000d261".parse().unwrap();
    assert_eq!(
        stack
            .mac_a
            .notice_port
            .deliver_notice(parent_central.clone(), closed_req)
            .await,
        ApprovalNoticeDelivery::NotHere
    );
    assert_eq!(
        captured_tokens_for(&stack.mac_a.capture_path, &local).len(),
        1
    );

    // 2. Reopen (Open, still unloaded) + open in a real Claude terminal on disk: awake
    // terminal tier gets it (Received), nothing loaded.
    reopen_parent(&stack, &parent, REOPEN_OP_1).await;
    seed_writable_claude_peer(&stack.mac_a.peer_registry_dir, &local);
    let term_req = holder.raise(&child, 1).await;
    notices_answered(&stack, 1).await;
    assert_eq!(stack.mac_a.claude_writer.received_prompts().len(), 1);
    assert!(stack.mac_a.claude_writer.received_prompts()[0].contains(term_req.as_str()));
    assert_eq!(
        captured_tokens_for(&stack.mac_a.capture_path, &local).len(),
        1,
        "awake terminal must prevent loading"
    );

    // 3. Terminal record gone from disk, ownership reports LiveWritable ->
    // wake enters 15 s wait; terminal closes during the wait -> retry loads and prompts!
    clear_claude_peers(&stack.mac_a.peer_registry_dir);
    stack
        .mac_a
        .ownership
        .set(LiveSessionOwnership::LiveWritable);
    stack.mac_a.notice_pauses.before_wake_load.hold_next();
    let wait_req = holder.raise(&child, 2).await;
    notices_answered(&stack, 2).await;
    let _ = stack
        .mac_a
        .notice_pauses
        .before_wake_load
        .until_held()
        .await;
    let start = stack.clock.monotonic_now();
    let wait_cp = stack.clock.wait_checkpoint();
    stack.mac_a.notice_pauses.before_wake_load.release();
    stack.mac_a.ownership.wait_checks(1).await;
    let _ = wait_for_active_wait_since(&stack.clock, wait_cp, start.after(Duration::from_secs(15)))
        .await;
    assert_eq!(
        captured_tokens_for(&stack.mac_a.capture_path, &local).len(),
        1
    );

    stack.mac_a.ownership.set(LiveSessionOwnership::NotLive);
    stack.clock.advance(Duration::from_secs(15)).unwrap();
    let prompt = tap.next().await;
    assert_eq!(prompt.session_id, local);
    assert!(prompt.text.contains(wait_req.as_str()), "{}", prompt.text);
    prompt.release().await;
    assert!(tap.none_waiting().await);

    // 4. Close and archive parent in Central, then mirror the authoritative archive via a
    // refused reopen: archived answers NotHere and nothing is loaded.
    close_parent_session(&stack, &parent, CLOSE_OP_2).await;
    let link = stack
        .mac_a
        .mac
        .system
        .central_calls()
        .registered_link()
        .unwrap();
    let ended = stack
        .mac_a
        .mac
        .system
        .central_calls()
        .call_on::<central_link_protocol::session_lifecycle_rpc::EndFleetSessionRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            fleet_identity_protocol::EndFleetSession {
                target: fleet_identity_protocol::EndSessionTarget::CentralId {
                    session_id: parent_central.clone(),
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
                },
                cause: fleet_identity_protocol::RouterEndCause::EndedForGood {},
            },
            stack.clock.monotonic_now().after(Duration::from_secs(15)),
        )
        .await;
    assert!(matches!(
        ended,
        switchboard_message_system::CentralWorkOutcome::Answered(
            fleet_identity_protocol::EndFleetSessionReply::Settled { .. }
        )
    ));
    let reopen_op = OperationId::try_from(REOPEN_OP_2.to_owned()).unwrap();
    if stack
        .mac_a
        .supervisor
        .reopen(ConversationReopenRequest {
            operation_id: reopen_op.clone(),
            target: parent.clone(),
            generation: None,
            requested_by: parent_operator(),
            approver: parent_operator(),
        })
        .await
        .is_ok()
    {
        let _ = stack
            .mac_a
            .supervisor
            .wait(collaboration_protocol::ConversationOperationWaitRequest {
                operation_id: reopen_op,
                timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(15).unwrap(),
            })
            .await;
    }
    assert_eq!(
        stack
            .mac_a
            .store
            .lock()
            .await
            .session_desired_state_by_id(&String::from(parent.session_id.clone()).parse().unwrap())
            .await
            .unwrap(),
        Some(switchboard_session_store_contracts::SessionDesiredState::Archived)
    );
    let archived_req: ApprovalRequestId = "019a0000-0000-7000-8000-00000000d262".parse().unwrap();
    let loads_before = captured_tokens_for(&stack.mac_a.capture_path, &local).len();
    assert_eq!(
        stack
            .mac_a
            .notice_port
            .deliver_notice(parent_central, archived_req)
            .await,
        ApprovalNoticeDelivery::NotHere
    );
    assert_eq!(
        captured_tokens_for(&stack.mac_a.capture_path, &local).len(),
        loads_before
    );
    assert!(tap.none_waiting().await);

    drop(holder);
    stack.close().await;
}

#[tokio::test]
async fn closing_during_load_logs_and_drops_and_run_replaced_after_load_delivers_to_replacement() {
    let logs = LogCapture::install();
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, local, mut holder, child) = sleeping_parent(&stack).await;

    // Subcase A: closed during load -> dropped with one warning log naming the request id.
    stack.mac_a.notice_pauses.before_wake_load.hold_next();
    let dropped_req = holder.raise(&child, 1).await;
    notices_answered(&stack, 1).await;
    let _ = stack
        .mac_a
        .notice_pauses
        .before_wake_load
        .until_held()
        .await;
    close_parent_session(&stack, &parent, CLOSE_OP_2).await;
    stack.mac_a.notice_pauses.before_wake_load.release();
    // The wake has ended when it says so; only then does "no prompt" mean anything.
    let given_up = logs
        .line_with(&["approval wake given up", dropped_req.as_str()])
        .await;
    assert!(given_up.contains("WARN"), "{given_up}");
    assert!(tap.none_waiting().await, "closed session must not prompt");

    // Subcase B: reopen, pause right after load (before handoff), replace run with a fresh
    // run G3, release handoff -> replacement run G3 receives the prompt.
    reopen_parent(&stack, &parent, REOPEN_OP_2).await;
    stack.mac_a.notice_pauses.before_wake_handoff.hold_next();
    let replaced_req = holder.raise(&child, 2).await;
    notices_answered(&stack, 2).await;
    let _ = stack
        .mac_a
        .notice_pauses
        .before_wake_handoff
        .until_held()
        .await;
    close_parent_session(&stack, &parent, "019a0000-0000-7000-8000-00000000d258").await;
    reopen_parent(&stack, &parent, "019a0000-0000-7000-8000-00000000d259").await;
    restore_parent(&stack, &parent, LOAD_OP).await;
    stack.mac_a.notice_pauses.before_wake_handoff.release();
    let prompt = tap.next().await;
    assert_eq!(prompt.session_id, local);
    assert!(prompt.text.contains(replaced_req.as_str()));
    prompt.release().await;
    assert!(tap.none_waiting().await);

    drop(holder);
    stack.close().await;
}

#[tokio::test]
async fn clock_advance_during_attempt_one_ownership_look_parks_for_next_pause_and_still_wakes() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (_parent, local, mut holder, child) = sleeping_parent(&stack).await;
    stack
        .mac_a
        .ownership
        .set(LiveSessionOwnership::LiveWritable);
    stack.mac_a.ownership.hold_next();
    let req = holder.raise(&child, 1).await;
    notices_answered(&stack, 1).await;
    stack.mac_a.ownership.until_held().await;

    // Earlier 15 s RPCs at tick 0 already satisfy `not_due_check_now(start + 15 s)` even while
    // attempt 1 is still held inside the look; advancing 15 s now makes attempt 1 park at 30 s.
    let start = stack.clock.monotonic_now();
    stack
        .clock
        .not_due_check_now(start.after(Duration::from_secs(15)))
        .await;
    stack.mac_a.ownership.set(LiveSessionOwnership::NotLive);
    let retry_cp = stack.clock.wait_checkpoint();
    stack.clock.advance(Duration::from_secs(15)).unwrap();
    stack.mac_a.ownership.release();
    let _ =
        wait_for_active_wait_since(&stack.clock, retry_cp, start.after(Duration::from_secs(30)))
            .await;
    assert!(tap.none_waiting().await);

    // Advancing by the next 15 s pause wakes the session and delivers the approval prompt.
    stack.clock.advance(Duration::from_secs(15)).unwrap();
    let prompt = tap.next().await;
    assert_eq!(prompt.session_id, local);
    assert!(prompt.text.contains(req.as_str()), "{}", prompt.text);
    prompt.release().await;

    drop(holder);
    stack.close().await;
}
