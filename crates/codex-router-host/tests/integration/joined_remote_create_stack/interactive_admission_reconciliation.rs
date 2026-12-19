//! Real approval, durable pending work, a restarted admission service and Hop 1.
use std::{os::unix::fs::PermissionsExt as _, sync::Arc, time::Duration};

use central_link_protocol::{
    MacCallKind, MacCallReply, SessionAdmissionApprovedReply, TypedCallResult,
};
use collaboration_contracts::{McpTokenAuthOutcome, SessionMcpTokenAuthenticator as _};
use collaboration_service::SessionMcpTokenRegistry;
use interactive_session_token_file::InteractiveSessionTokenFiles;
use router_clock::RuntimeClock as _;
use serde_json::json;
use switchboard_message_system::{
    MACHINE_LOCAL_DATABASE, MessageSystemObservation, MessageSystemReason, MessageSystemStatus,
    pending_session_admission_store::PendingSessionAdmissionStore,
    session_proof::{RequestSessionProofProvider as _, RequestSessionProofRefusal},
};
use switchboard_session_registration::{
    InteractiveAdmissionInput, InteractiveSessionAdmissionService, SessionAdmissionPushWake,
    WakeSessionProof, run_interactive_admission_reconciler,
};
use tokio_util::sync::CancellationToken;

use super::super::fixture_admissions::{admit_approved, admitted, raise_admission_approval};
use super::{MacNode, TwoMacRemoteCreateStack, address, create_call, interactive_ref};

fn input(stack: &TwoMacRemoteCreateStack, id: &str) -> InteractiveAdmissionInput {
    InteractiveAdmissionInput {
        session_id: id.to_owned(),
        workspace_id: stack.workspace_a.as_str().to_owned(),
        harness: Some("claude".to_owned()),
        approval_id: None,
    }
}

fn observation(status: MessageSystemStatus) -> MessageSystemObservation {
    MessageSystemObservation {
        status,
        reason: MessageSystemReason::NoReason,
    }
}

async fn assert_hop_one(mac: &MacNode, tokens: Arc<SessionMcpTokenRegistry>, id: &str) {
    let session = interactive_ref(mac, "claude", id);
    let files = InteractiveSessionTokenFiles::new(&mac.router_root);
    assert_eq!(
        files.path_for(id).metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    let token = files.read(id).unwrap().unwrap();
    assert_eq!(
        tokens.authenticate(&token),
        McpTokenAuthOutcome::Authenticated(session.clone())
    );
    let refused = mac
        .mcp_call_with_tokens(
            tokens.clone(),
            collaboration_protocol::COORDINATION_MCP_PATH,
            None,
            "wake_list",
            json!({"callerSessionId":id}),
        )
        .await;
    assert!(
        refused.to_string().contains("authenticationRequired"),
        "{refused}"
    );
    let call = create_call("019a0000-0000-7000-8000-000000003711", mac, &session, false);
    let answer = mac
        .mcp_call_with_tokens(
            tokens,
            collaboration_protocol::SESSION_MCP_PATH,
            Some(&token),
            "conversation_create",
            call.pointer("/params/arguments").unwrap().clone(),
        )
        .await;
    assert!(
        answer.get("error").is_none()
            && answer.get("result").is_some()
            && answer.pointer("/result/isError") != Some(&json!(true)),
        "{answer}"
    );
}

fn queued_service(mac: &MacNode) -> Arc<InteractiveSessionAdmissionService> {
    Arc::new(
        mac.restarted_admission(mac.restarted_credentials(), mac.mcp_tokens.clone())
            .with_pending_admission_store(&mac.router_root),
    )
}

async fn wait_for_protection(condition: impl Fn() -> bool) {
    loop {
        if condition() {
            return;
        }
        tokio::task::yield_now().await;
    }
}

async fn wait_for_empty_pending_store(store: &mut PendingSessionAdmissionStore) {
    loop {
        if store.list().await.unwrap().is_empty() {
            return;
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn owner_approval_push_claims_and_issues_the_bearer_without_clock_advance() {
    let wake = Arc::new(SessionAdmissionPushWake::default());
    let stack = TwoMacRemoteCreateStack::start_with_admission_push(wake.clone()).await;
    let mac = &stack.mac_a;
    let id = "pushed-chat";
    let service = queued_service(mac);
    let approval = raise_admission_approval(&service, input(&stack, id))
        .await
        .unwrap()
        .unwrap();
    let mut queue =
        PendingSessionAdmissionStore::open(&mac.router_root.join(MACHINE_LOCAL_DATABASE))
            .await
            .unwrap();
    assert_eq!(queue.list().await.unwrap().len(), 1);
    let stop = CancellationToken::new();
    let task = tokio::spawn(run_interactive_admission_reconciler(
        mac.mac.system.status(),
        service,
        Some(wake),
        stack.clock.clone(),
        stop.clone(),
    ));
    let before = stack.clock.monotonic_now();
    stack
        .clock
        .not_due_check_now(before.after(Duration::from_secs(3)))
        .await;
    assert!(
        InteractiveSessionTokenFiles::new(&mac.router_root)
            .read(id)
            .unwrap()
            .is_none()
    );
    stack
        .central
        .approve_session_as_owner(&approval)
        .await
        .unwrap();

    let kind = MacCallKind::SessionAdmissionApproved;
    let wire = mac
        .wire
        .until(|log| {
            log.mac_calls(kind)
                .first()
                .is_some_and(|call| log.mac_reply(call).is_some())
        })
        .await;
    let calls = wire.mac_calls(kind);
    assert_eq!(calls.len(), 1);
    assert!(matches!(
        wire.mac_reply(calls.first().unwrap()),
        Some(TypedCallResult::Answered { reply: MacCallReply::SessionAdmissionApproved(envelope) })
            if matches!(envelope.body, SessionAdmissionApprovedReply::Received {})
    ));
    assert!(stack.mac_b.wire.log().mac_calls(kind).is_empty());
    wait_for_empty_pending_store(&mut queue).await;
    assert!(
        mac.credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&id.parse().unwrap())
            .await
            .unwrap()
            .is_some()
    );
    assert_hop_one(mac, mac.mcp_tokens.clone(), id).await;
    assert_eq!(stack.clock.monotonic_now(), before);
    stop.cancel();
    task.await.unwrap().unwrap();
    queue.close().await.unwrap();
    stack.close().await;
}

#[tokio::test]
async fn wait_confirmation_and_reconciler_converge_in_both_claim_orders() {
    use switchboard_session_registration::{
        InteractiveAdmissionDisposition, SessionApprovalStanding, WorkspaceAction, WorkspaceReply,
    };
    for foreground_first in [true, false] {
        let stack = TwoMacRemoteCreateStack::start().await;
        let mac = &stack.mac_a;
        let id = "race-chat";
        let session = interactive_ref(mac, "claude", id);
        let service = queued_service(mac);
        let approval = raise_admission_approval(&service, input(&stack, id))
            .await
            .unwrap()
            .unwrap();
        let stop = CancellationToken::new();
        let task = tokio::spawn(run_interactive_admission_reconciler(
            mac.mac.system.status(),
            service.clone(),
            None,
            stack.clock.clone(),
            stop.clone(),
        ));
        let delay = Duration::from_secs(3);
        stack
            .clock
            .not_due_check_now(stack.clock.monotonic_now().after(delay))
            .await;
        stack
            .central
            .approve_session_as_owner(&approval)
            .await
            .unwrap();

        // The waiter's poll and the background check must both see Approved.
        // Keep the first claimant inside the bearer drain until the wire shows both.
        let poll = service
            .workspace_action(WorkspaceAction::Poll {
                session_id: id.to_owned(),
                harness: "claude".to_owned(),
                workspace_id: stack.workspace_a.clone(),
                approval_id: approval.parse().unwrap(),
            })
            .await
            .unwrap();
        assert!(matches!(poll, WorkspaceReply::Approval { approval }
            if approval.standing == SessionApprovalStanding::Approved));
        let hold = mac
            .mcp_tokens
            .begin_bearerless_call(&session.session_id)
            .unwrap();
        let marked = || {
            mac.mcp_tokens
                .session_requires_bearer_token(&session.session_id)
        };
        if !foreground_first {
            stack.clock.advance(delay).unwrap();
            wait_for_protection(marked).await;
        }
        let request = InteractiveAdmissionInput {
            approval_id: Some(approval.clone()),
            ..input(&stack, id)
        };
        let confirming = tokio::spawn({
            let service = service.clone();
            async move { service.admit(request).await }
        });
        if foreground_first {
            wait_for_protection(marked).await;
            stack.clock.advance(delay).unwrap();
        }
        mac.wire
            .until(|log| log.approved_reads(&approval) >= 2)
            .await;
        assert!(!confirming.is_finished());
        let files = InteractiveSessionTokenFiles::new(&mac.router_root);
        assert!(files.read(id).unwrap().is_none());
        drop(hold);
        let confirmed = admitted(confirming.await.unwrap().unwrap()).unwrap();
        assert_eq!(
            confirmed.disposition,
            if foreground_first {
                InteractiveAdmissionDisposition::Registered
            } else {
                InteractiveAdmissionDisposition::AlreadyAdmitted
            }
        );
        let token = files.read(id).unwrap().unwrap();
        assert_eq!(
            mac.mcp_tokens.authenticate(&token),
            McpTokenAuthOutcome::Authenticated(session)
        );
        let rows = mac
            .credentials
            .lock()
            .await
            .list_session_credentials()
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows.first().unwrap().central_session_id,
            confirmed.central_session_id
        );
        let mut queue =
            PendingSessionAdmissionStore::open(&mac.router_root.join(MACHINE_LOCAL_DATABASE))
                .await
                .unwrap();
        assert!(queue.list().await.unwrap().is_empty());
        queue.close().await.unwrap();
        stop.cancel();
        task.await.unwrap().unwrap();
        stack.close().await;
    }
}

#[tokio::test]
async fn automatic_claim_after_restart_saves_the_credential_and_protects_the_file() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac = &stack.mac_a;
    let id = "queued-chat";
    let session = interactive_ref(mac, "claude", id);
    let first = queued_service(mac);
    let approval = raise_admission_approval(&first, input(&stack, id))
        .await
        .unwrap()
        .unwrap();
    first.retire().await;
    drop(first);
    let mut store =
        PendingSessionAdmissionStore::open(&mac.router_root.join(MACHINE_LOCAL_DATABASE))
            .await
            .unwrap();
    let rows = store.list().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows.first().unwrap().approval_id.as_str(), approval);
    assert!(
        InteractiveSessionTokenFiles::new(&mac.router_root)
            .read(id)
            .unwrap()
            .is_none()
    );
    assert!(
        mac.credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&id.parse().unwrap())
            .await
            .unwrap()
            .is_none()
    );

    stack
        .central
        .approve_session_as_owner(&approval)
        .await
        .unwrap();
    let hold = mac
        .mcp_tokens
        .begin_bearerless_call(&session.session_id)
        .unwrap();
    let stop = CancellationToken::new();
    let task = tokio::spawn(run_interactive_admission_reconciler(
        mac.mac.system.status(),
        queued_service(mac),
        None,
        stack.clock.clone(),
        stop.clone(),
    ));
    wait_for_protection(|| {
        mac.mcp_tokens
            .session_requires_bearer_token(&session.session_id)
    })
    .await;
    assert!(
        mac.credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&id.parse().unwrap())
            .await
            .unwrap()
            .is_none()
    );
    drop(hold);
    wait_for_empty_pending_store(&mut store).await;
    assert!(
        mac.credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&id.parse().unwrap())
            .await
            .unwrap()
            .is_some()
    );
    assert_hop_one(mac, mac.mcp_tokens.clone(), id).await;
    stop.cancel();
    task.await.unwrap().unwrap();
    store.close().await.unwrap();
    stack.close().await;
}

#[tokio::test]
async fn closed_proof_wakes_reload_without_waiting_for_its_own_bearerless_call() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac = &stack.mac_a;
    let id = "closed-proof-chat";
    let session = interactive_ref(mac, "claude", id);
    admit_approved(&stack.central, &mac.interactive, input(&stack, id))
        .await
        .unwrap();
    let tokens = Arc::new(SessionMcpTokenRegistry::new());
    let hold = tokens.begin_bearerless_call(&session.session_id).unwrap();
    let credentials = mac.restarted_credentials();
    let service = Arc::new(mac.restarted_admission(credentials.clone(), tokens.clone()));
    let proof = WakeSessionProof::default().with_interactive_sessions(Arc::downgrade(&credentials));
    let stop = CancellationToken::new();
    // No connect event or clock advance can cause this reload.
    let (_status, observed) =
        tokio::sync::watch::channel(observation(MessageSystemStatus::Connecting));
    let task = tokio::spawn(run_interactive_admission_reconciler(
        observed,
        service,
        None,
        stack.clock.clone(),
        stop.clone(),
    ));
    let address = address(mac, id);
    assert_eq!(
        proof.current_local_binding(&address).await,
        Err(RequestSessionProofRefusal::TemporarilyUnavailable)
    );
    wait_for_protection(|| tokens.session_requires_bearer_token(&session.session_id)).await;
    assert_eq!(
        proof.current_proof(&address).await.map(|_| ()),
        Err(RequestSessionProofRefusal::TemporarilyUnavailable)
    );
    assert!(!credentials.get().unwrap().interactive_proofs_open());
    drop(hold);
    wait_for_protection(|| credentials.get().unwrap().interactive_proofs_open()).await;
    assert_eq!(proof.current_local_binding(&address).await, Ok(()));
    assert!(proof.current_proof(&address).await.is_ok());
    assert_hop_one(mac, tokens, id).await;
    stop.cancel();
    task.await.unwrap().unwrap();
    stack.close().await;
}

#[tokio::test]
async fn unreadable_store_reloads_on_capped_backoff_without_a_reconnect() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac = &stack.mac_a;
    let id = "reload-timer-chat";
    admit_approved(&stack.central, &mac.interactive, input(&stack, id))
        .await
        .unwrap();
    let sql = "UPDATE session_credentials SET workspace_id = ? WHERE agent_session_id = ?";
    mac.alter_credentials(sql, ["invalid", id]).await;
    let credentials = mac.restarted_credentials();
    let service = Arc::new(mac.restarted_admission(
        credentials.clone(),
        Arc::new(SessionMcpTokenRegistry::new()),
    ));
    assert!(service.reload_bearers().await.is_err());
    let stop = CancellationToken::new();
    let (_status, observed) =
        tokio::sync::watch::channel(observation(MessageSystemStatus::Connecting));
    let task = tokio::spawn(run_interactive_admission_reconciler(
        observed,
        service,
        None,
        stack.clock.clone(),
        stop.clone(),
    ));
    for (index, seconds) in [2, 4, 8, 16, 30, 30].into_iter().enumerate() {
        let delay = Duration::from_secs(seconds);
        stack
            .clock
            .not_due_check_now(stack.clock.monotonic_now().after(delay))
            .await;
        assert!(!credentials.get().unwrap().interactive_proofs_open());
        if index == 5 {
            mac.alter_credentials(sql, [stack.workspace_a.as_str(), id])
                .await;
        }
        stack.clock.advance(delay).unwrap();
    }
    wait_for_protection(|| credentials.get().unwrap().interactive_proofs_open()).await;
    stop.cancel();
    task.await.unwrap().unwrap();
    stack.close().await;
}
