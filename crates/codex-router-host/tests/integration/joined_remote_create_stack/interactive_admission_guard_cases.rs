//! The guards around interactive admission, against a real Tokio Central and real Hop 1
//! MCP: a bearerless call that named a chat before its admission holds the credential
//! commit until it ends; a retired admission service writes and binds nothing; a credentials
//! store that cannot be read keeps every interactive proof refused until a reload succeeds;
//! and a credential from an earlier enrollment proves nothing, gets no token and is no
//! sighting, while staying bearer-required.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Joined E2E cases fail immediately on broken fixture preconditions."
)]

use std::sync::Arc;

use codex_router_host::recipient_session_inventory::AdmittedInteractiveSessionInventory;
use collaboration_contracts::{McpTokenAuthOutcome, SessionMcpTokenAuthenticator as _};
use collaboration_protocol::{EndpointId, EndpointRef, SessionId, SessionRef};
use collaboration_service::SessionMcpTokenRegistry;
use interactive_session_token_file::InteractiveSessionTokenFiles;
use serde_json::json;
use switchboard_message_custody::recipient_sessions::{
    SessionInventory as _, SessionInventoryAnswer,
};
use switchboard_message_system::session_proof::{
    RequestSessionProofProvider as _, RequestSessionProofRefusal,
};
use switchboard_session_registration::{
    InteractiveAdmissionInput, InteractiveAdmissionRefusal, WakeSessionProof,
};

use super::fixture::{MacNode, TwoMacRemoteCreateStack};
use super::fixture_admissions::{admit_approved, admitted, raise_admission_approval};

/// Every yield gives the spawned admission a turn; nothing here waits on time.
const YIELDS_BEFORE_GIVING_UP: usize = 10_000;

fn chat_ref(mac: &MacNode, harness: &str, session_id: &str) -> SessionRef {
    SessionRef {
        endpoint: EndpointRef {
            service_id: mac.endpoint.service_id.clone(),
            endpoint_id: EndpointId::try_from(format!("{harness}-local")).unwrap(),
        },
        session_id: SessionId::try_from(session_id.to_owned()).unwrap(),
    }
}

fn address(mac: &MacNode, session_id: &str) -> workspace_ids::SessionRef {
    workspace_ids::SessionRef {
        machine_id: mac.machine_id.clone(),
        session_id: session_id.parse().unwrap(),
    }
}

fn admit_input(
    stack: &TwoMacRemoteCreateStack,
    session_id: &str,
    harness: &str,
) -> InteractiveAdmissionInput {
    InteractiveAdmissionInput {
        session_id: session_id.to_owned(),
        workspace_id: stack.workspace_a.as_str().to_owned(),
        harness: Some(harness.to_owned()),
        approval_id: None,
    }
}

/// `session_id`'s admission input carrying its owner's approval, raised and approved at
/// Central before any bearerless call below begins.
async fn approved_input(
    stack: &TwoMacRemoteCreateStack,
    session_id: &str,
    harness: &str,
) -> InteractiveAdmissionInput {
    let input = admit_input(stack, session_id, harness);
    let Ok(approval_id) = raise_admission_approval(&stack.mac_a.interactive, input.clone())
        .await
        .unwrap()
    else {
        panic!("{session_id} was already admitted");
    };
    stack
        .central
        .approve_session_as_owner(&approval_id)
        .await
        .unwrap();
    InteractiveAdmissionInput {
        approval_id: Some(approval_id),
        ..input
    }
}

async fn holds_any_credential(mac: &MacNode, session_id: &str) -> bool {
    mac.credentials
        .lock()
        .await
        .lookup_session_credential_by_agent_session_id(&session_id.parse().unwrap())
        .await
        .unwrap()
        .is_some()
}

/// Yields until `tokens` requires a bearer for `session`: the admission has marked it.
async fn until_marked(tokens: &SessionMcpTokenRegistry, session: &SessionRef) {
    for _ in 0..YIELDS_BEFORE_GIVING_UP {
        if tokens.session_requires_bearer_token(&session.session_id) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the admission never marked {session:?} bearer-required");
}

#[tokio::test]
async fn a_bearerless_call_running_before_admission_holds_the_credential_commit_until_it_ends() {
    // Arrange: a bearerless call naming the chat passed the bearer check before admission.
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let chat = "race-cursor-chat";
    let session = chat_ref(mac_a, "cursor", chat);
    let token_file = InteractiveSessionTokenFiles::new(&mac_a.router_root).path_for(chat);
    let input = approved_input(&stack, chat, "cursor").await;
    let running_call = mac_a
        .mcp_tokens
        .begin_bearerless_call(&session.session_id)
        .unwrap();

    // Act: the chat is admitted while that call is still running.
    let admitting = tokio::spawn({
        let interactive = mac_a.interactive.clone();
        async move { interactive.admit(input).await }
    });
    until_marked(&mac_a.mcp_tokens, &session).await;
    let late_bearerless = mac_a
        .mcp_call_with_tokens(
            mac_a.mcp_tokens.clone(),
            collaboration_protocol::COORDINATION_MCP_PATH,
            None,
            "wake_list",
            json!({"callerSessionId": chat}),
        )
        .await;

    // Meanwhile a whole admission of another chat, through its own service and Central,
    // runs to the end: the paused admission had every chance to commit.
    admit_approved(
        &stack.central,
        &mac_a.restarted_admission(mac_a.interactive_sessions.clone(), mac_a.mcp_tokens.clone()),
        admit_input(&stack, "race-witness-chat", "claude"),
    )
    .await
    .unwrap();
    for _ in 0..YIELDS_BEFORE_GIVING_UP {
        tokio::task::yield_now().await;
    }

    // Assert: a bearerless call after the mark is refused, and nothing the running call
    // could use exists until it ends.
    assert!(
        late_bearerless
            .to_string()
            .contains("authenticationRequired"),
        "{late_bearerless}"
    );
    assert!(!holds_any_credential(mac_a, chat).await);
    assert!(!token_file.exists());
    assert!(!admitting.is_finished());
    drop(running_call);
    let admitted = admitted(admitting.await.unwrap().unwrap()).unwrap();
    assert_eq!(admitted.session, session);
    assert!(holds_any_credential(mac_a, chat).await);
    let token = std::fs::read_to_string(&token_file).unwrap();
    assert_eq!(
        mac_a
            .mcp_tokens
            .admitted_interactive_session(&session.session_id),
        Some(session.clone()),
        "once admitted, the chat may name itself without its token"
    );
    assert_eq!(
        mac_a.mcp_tokens.authenticate(&token),
        McpTokenAuthOutcome::Authenticated(session)
    );

    stack.close().await;
}

#[tokio::test]
async fn a_retired_admission_service_writes_no_token_file_and_binds_nothing() {
    // Arrange: a runtime's admission service, paused before its commit by a running
    // bearerless call naming the chat.
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let chat = "retired-runtime-chat";
    let session = chat_ref(mac_a, "claude", chat);
    let token_file = InteractiveSessionTokenFiles::new(&mac_a.router_root).path_for(chat);
    let tokens = mac_a.mcp_tokens.clone();
    let retiring =
        Arc::new(mac_a.restarted_admission(mac_a.interactive_sessions.clone(), tokens.clone()));
    let input = approved_input(&stack, chat, "claude").await;
    let running_call = tokens.begin_bearerless_call(&session.session_id).unwrap();
    let admitting = tokio::spawn({
        let retiring = retiring.clone();
        let input = input.clone();
        async move { retiring.admit(input).await }
    });
    until_marked(&tokens, &session).await;

    // Act: the runtime shuts down and retires the service.
    retiring.retire().await;
    let paused = admitting.await.unwrap();
    let after = retiring.admit(input).await;
    drop(running_call);

    // Assert: neither admission wrote a file, bound a token or stored a credential.
    assert!(
        matches!(paused, Err(InteractiveAdmissionRefusal::Retired)),
        "{paused:?}"
    );
    assert!(
        matches!(after, Err(InteractiveAdmissionRefusal::Retired)),
        "{after:?}"
    );
    assert!(!token_file.exists());
    assert!(!tokens.has_bound_token(&session));
    assert!(!holds_any_credential(mac_a, chat).await);

    stack.close().await;
}

#[tokio::test]
async fn an_unreadable_credentials_store_keeps_every_interactive_proof_refused_until_a_reload() {
    // Arrange: two admitted chats; one row is damaged while the Host is down.
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let (healthy, damaged) = ("gate-claude-chat", "gate-codex-chat");
    for (chat, harness) in [(healthy, "claude"), (damaged, "codex")] {
        admit_approved(
            &stack.central,
            &mac_a.interactive,
            admit_input(&stack, chat, harness),
        )
        .await
        .unwrap();
    }
    let set_workspace: &'static str =
        "UPDATE session_credentials SET workspace_id = ? WHERE agent_session_id = ?";
    mac_a
        .alter_credentials(set_workspace, ["not-a-workspace", damaged])
        .await;

    // Act: the restarted Host's reload cannot read the store.
    let credentials = mac_a.restarted_credentials();
    let tokens = Arc::new(SessionMcpTokenRegistry::new());
    let restarted = mac_a.restarted_admission(credentials.clone(), tokens.clone());
    let reloaded = restarted.reload_bearers().await;
    let proof = WakeSessionProof::default().with_interactive_sessions(Arc::downgrade(&credentials));
    let healthy_address = address(mac_a, healthy);
    let binding_while_closed = proof.current_local_binding(&healthy_address).await;
    let proof_while_closed = proof.current_proof(&healthy_address).await.map(|_| ());
    let admit_while_closed = restarted
        .admit(admit_input(&stack, healthy, "claude"))
        .await;

    // Assert: the healthy chat's valid row proves nothing, and admission refuses.
    assert!(reloaded.is_err());
    assert_eq!(
        binding_while_closed,
        Err(RequestSessionProofRefusal::TemporarilyUnavailable)
    );
    assert_eq!(
        proof_while_closed,
        Err(RequestSessionProofRefusal::TemporarilyUnavailable)
    );
    assert!(
        matches!(
            admit_while_closed,
            Err(InteractiveAdmissionRefusal::StoredSessionsUnreadable(_))
        ),
        "{admit_while_closed:?}"
    );

    // Act: the row is repaired and the chat admitted again, which reloads first.
    mac_a
        .alter_credentials(set_workspace, [stack.workspace_a.as_str(), damaged])
        .await;
    let readmitted = admitted(
        restarted
            .admit(admit_input(&stack, healthy, "claude"))
            .await
            .unwrap(),
    )
    .unwrap();

    // Assert: every stored chat is bearer-required again before any proof answers.
    assert_eq!(
        readmitted.disposition,
        switchboard_session_registration::InteractiveAdmissionDisposition::AlreadyAdmitted
    );
    assert!(tokens.session_requires_bearer_token(&chat_ref(mac_a, "codex", damaged).session_id));
    assert_eq!(proof.current_local_binding(&healthy_address).await, Ok(()));

    stack.close().await;
}

#[tokio::test]
async fn a_credential_from_an_earlier_enrollment_gets_no_token_and_is_no_sighting() {
    // Arrange: two admitted chats; one row belongs to an earlier enrollment.
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let (current, earlier) = ("enrolled-cursor-chat", "earlier-cursor-chat");
    for chat in [current, earlier] {
        admit_approved(
            &stack.central,
            &mac_a.interactive,
            admit_input(&stack, chat, "cursor"),
        )
        .await
        .unwrap();
    }
    let files = InteractiveSessionTokenFiles::new(&mac_a.router_root);
    let current_token = std::fs::read_to_string(files.path_for(current)).unwrap();
    let earlier_token = std::fs::read_to_string(files.path_for(earlier)).unwrap();
    mac_a
        .alter_credentials(
            "UPDATE session_credentials SET enrollment_id = ? WHERE agent_session_id = ?",
            ["019f0000-0000-7000-8000-0000000e0001", earlier],
        )
        .await;

    // Act: a restarted Host reloads.
    let credentials = mac_a.restarted_credentials();
    let tokens = Arc::new(SessionMcpTokenRegistry::new());
    let report = mac_a
        .restarted_admission(credentials.clone(), tokens.clone())
        .reload_bearers()
        .await
        .unwrap();
    let inventory = AdmittedInteractiveSessionInventory::new(Arc::downgrade(&credentials));
    let current_sighting = inventory.lookup_session(&current.parse().unwrap()).await;
    let earlier_sighting = inventory.lookup_session(&earlier.parse().unwrap()).await;

    // Assert: only the current enrollment's chat is re-bound and counted on this Mac; the
    // earlier one stays bearer-required with no usable token.
    assert_eq!(report.outside_active_enrollment, 1);
    assert_eq!(
        tokens.authenticate(&current_token),
        McpTokenAuthOutcome::Authenticated(chat_ref(mac_a, "cursor", current))
    );
    assert_eq!(
        tokens.authenticate(&earlier_token),
        McpTokenAuthOutcome::Rejected
    );
    assert!(tokens.session_requires_bearer_token(&chat_ref(mac_a, "cursor", earlier).session_id));
    assert_eq!(current_sighting, SessionInventoryAnswer::Complete(1));
    assert_eq!(earlier_sighting, SessionInventoryAnswer::Complete(0));

    stack.close().await;
}

#[tokio::test]
async fn a_bearerless_call_running_during_reload_holds_interactive_proofs_closed_until_it_ends() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let chat = "reload-drain-cursor-chat";
    let session = chat_ref(mac_a, "cursor", chat);
    admit_approved(
        &stack.central,
        &mac_a.interactive,
        admit_input(&stack, chat, "cursor"),
    )
    .await
    .unwrap();

    // Restart with a fresh bearer registry that already has an in-flight bearerless call.
    let credentials = mac_a.restarted_credentials();
    let tokens = Arc::new(SessionMcpTokenRegistry::new());
    let running_call = tokens.begin_bearerless_call(&session.session_id).unwrap();
    let admission = Arc::new(mac_a.restarted_admission(credentials.clone(), tokens.clone()));
    let reloading = tokio::spawn({
        let admission = admission.clone();
        async move { admission.reload_bearers().await }
    });
    until_marked(&tokens, &session).await;
    for _ in 0..YIELDS_BEFORE_GIVING_UP {
        tokio::task::yield_now().await;
    }

    assert!(!credentials.get().unwrap().interactive_proofs_open());
    assert!(!reloading.is_finished());

    drop(running_call);
    let report = reloading.await.unwrap().unwrap();
    assert_eq!(report.rebound, 1);
    assert!(credentials.get().unwrap().interactive_proofs_open());

    stack.close().await;
}
