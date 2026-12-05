//! Interactive session admission against a real Tokio Central, two enrolled Macs, real
//! Hop 1 MCP and a scripted ACP peer: admission registers a directly opened chat with
//! Central, its credential proves Central-backed calls, it starts local and cross-Mac
//! delegates over its own bearer token, re-admission is idempotent, and a restarted
//! Host's token registry re-binds the same token files.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Joined E2E cases fail immediately on broken fixture preconditions."
)]

use std::{os::unix::fs::PermissionsExt as _, sync::Arc};

use central_storage::{SqlValue, Statement};
use codex_router_host::{AdmittedSessionSummary, HostInteractiveSessionBearers};
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_contracts::{McpTokenAuthOutcome, SessionMcpTokenAuthenticator as _};
use collaboration_protocol::{
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, EndpointId, EndpointRef, OperationId, SessionId, SessionRef,
};
use collaboration_service::SessionMcpTokenRegistry;
use interactive_session_token_file::InteractiveSessionTokenFiles;
use serde_json::{Value, json};
use switchboard_message_system::session_proof::{
    RequestSessionProofProvider as _, RequestSessionProofRefusal,
};
use switchboard_session_registration::{
    InteractiveAdmissionInput, InteractiveSessionAdmissionService, WakeSessionProof,
};

use super::fixture::{MacNode, TwoMacRemoteCreateStack, post_mcp_http};

const HARNESS_CHATS: [(&str, &str); 4] = [
    ("antigravity", "agy-chat-1"),
    ("claude", "claude-chat-1"),
    ("codex", "codex-thread-1"),
    ("cursor", "cursor-chat-1"),
];

fn interactive_ref(mac: &MacNode, harness: &str, session_id: &str) -> SessionRef {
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

fn create_call(op_id: &str, target: &MacNode, parent: &SessionRef, remote: bool) -> Value {
    let mut arguments = json!({
        "operationId": op_id,
        "endpoint": {
            "serviceId": target.endpoint.service_id,
            "endpointId": "claude-local",
        },
        "workingDirectory": target.root.path().to_string_lossy(),
        "access": "workspace-write",
        "mode": "acceptEdits",
        "createdBy": {
            "endpoint": {
                "serviceId": parent.endpoint.service_id,
                "endpointId": parent.endpoint.endpoint_id,
            },
            "sessionId": parent.session_id,
        },
    });
    if remote {
        arguments.as_object_mut().unwrap().insert(
            "targetMachineId".to_owned(),
            json!(target.machine_id.as_str()),
        );
    }
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "conversation_create", "arguments": arguments },
    })
}

async fn central_rows(
    stack: &TwoMacRemoteCreateStack,
    sql: &'static str,
    arg: &str,
) -> Vec<Vec<SqlValue>> {
    stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .read(Statement {
            sql,
            args: vec![SqlValue::Text(arg.to_owned())],
        })
        .await
        .unwrap()
        .rows
}

/// The delegates Central recorded under `parent_central_id`, as `(machine, agent session)`.
async fn delegates_of(
    stack: &TwoMacRemoteCreateStack,
    parent_central_id: &str,
) -> Vec<(String, String)> {
    central_rows(
        stack,
        "SELECT s.current_machine_id, s.current_agent_session_id \
         FROM actor_machine_sessions s \
         JOIN actor_delegates d ON d.delegate_session_id = s.central_session_id \
         WHERE d.parent_session_id = ? ORDER BY s.current_agent_session_id",
        parent_central_id,
    )
    .await
    .into_iter()
    .map(|row| match row.as_slice() {
        [SqlValue::Text(machine), SqlValue::Text(agent)] => (machine.clone(), agent.clone()),
        other => panic!("unexpected delegate row {other:?}"),
    })
    .collect()
}

#[tokio::test]
async fn admitted_interactive_sessions_prove_themselves_start_delegates_and_survive_restart() {
    let stack = TwoMacRemoteCreateStack::start().await;
    let mac_a = &stack.mac_a;
    let proof = WakeSessionProof::default()
        .with_interactive_sessions(Arc::downgrade(&mac_a.interactive_sessions));

    // A chat nobody admitted has no Central proof: custody reports NotRegistered, which
    // the message unit answers as `sessionNotAdmitted`.
    let never = address(mac_a, "never-admitted");
    assert_eq!(
        proof.current_local_binding(&never).await,
        Err(RequestSessionProofRefusal::NotRegistered)
    );
    assert_eq!(
        proof.current_proof(&never).await.map(|_| ()),
        Err(RequestSessionProofRefusal::NotRegistered)
    );

    let mut admitted_chats = Vec::new();
    for (index, (harness, session_id)) in HARNESS_CHATS.into_iter().enumerate() {
        let parent = interactive_ref(mac_a, harness, session_id);
        let admitted = AdmittedSessionSummary::from(
            mac_a
                .interactive
                .admit(InteractiveAdmissionInput {
                    session_id: session_id.to_owned(),
                    workspace_id: stack.workspace_a.as_str().to_owned(),
                    harness: Some(harness.to_owned()),
                })
                .await
                .unwrap_or_else(|refusal| panic!("admit {harness}: {refusal}")),
        );

        // Admission answers exactly what it registered.
        assert!(!admitted.already_admitted);
        assert_eq!(admitted.harness, harness);
        assert_eq!(admitted.endpoint_id, format!("{harness}-local"));
        assert_eq!(admitted.workspace_id, stack.workspace_a.as_str());
        let token_file = InteractiveSessionTokenFiles::new(&mac_a.router_root).path_for(session_id);
        assert_eq!(admitted.token_file_path, token_file);

        // Central registered this exact address as an operator-created ordinary session.
        let registered = central_rows(
            &stack,
            "SELECT central_session_id, current_machine_id FROM actor_machine_sessions \
             WHERE current_agent_session_id = ?",
            session_id,
        )
        .await;
        assert_eq!(
            registered,
            vec![vec![
                SqlValue::Text(admitted.central_session_id.clone()),
                SqlValue::Text(mac_a.machine_id.as_str().to_owned()),
            ]]
        );

        // The sealed secret lives in the private credentials store under that Central id.
        let row = mac_a
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&session_id.parse().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.central_session_id.as_str(), admitted.central_session_id);
        assert_eq!(row.workspace_id, stack.workspace_a);
        assert_eq!(row.agent_program.as_str(), harness);
        assert_eq!(row.endpoint_id, format!("{harness}-local"));
        let database = mac_a.router_root.join("credentials.sqlite");
        assert_eq!(
            std::fs::metadata(&database).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // The persistent token is private and authenticates as the exact SessionRef.
        assert_eq!(
            std::fs::metadata(&token_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(token_file.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let token = std::fs::read_to_string(&token_file).unwrap();
        assert_eq!(
            mac_a.mcp_tokens.authenticate(&token),
            McpTokenAuthOutcome::Authenticated(parent.clone())
        );

        // Central-backed calls get the admitted session's proof.
        let chat = address(mac_a, session_id);
        assert_eq!(proof.current_local_binding(&chat).await, Ok(()));
        assert_eq!(
            proof
                .current_proof(&chat)
                .await
                .unwrap()
                .central_session_id
                .as_str(),
            admitted.central_session_id
        );

        // The chat starts a delegate on this Mac with its own bearer token.
        let op_id = format!("019a0000-0000-7000-8000-0000000031{index:02}");
        let (status, body) = post_mcp_http(
            mac_a.mcp_addr,
            Some(&token),
            &create_call(&op_id, mac_a, &parent, false),
        )
        .await;
        assert_eq!(status, 200, "{harness} local create: {body}");
        assert!(
            !body.contains("\"isError\":true"),
            "{harness} local create refused: {body}"
        );
        let waited = mac_a
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id: OperationId::try_from(op_id).unwrap(),
                timeout_seconds: collaboration_protocol::PositiveSeconds::try_from(15).unwrap(),
            })
            .await
            .unwrap();
        let ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } = waited.output
        else {
            panic!(
                "{harness} parent: expected a Created delegate, got {:?}",
                waited.output
            );
        };
        assert_eq!(
            delegates_of(&stack, &admitted.central_session_id).await,
            vec![(
                mac_a.machine_id.as_str().to_owned(),
                String::from(target.session_id)
            )],
            "Central must record the delegate under the admitted {harness} parent"
        );

        // Admitting again keeps the same credential and token.
        let again = AdmittedSessionSummary::from(
            mac_a
                .interactive
                .admit(InteractiveAdmissionInput {
                    session_id: session_id.to_owned(),
                    workspace_id: stack.workspace_a.as_str().to_owned(),
                    harness: Some(harness.to_owned()),
                })
                .await
                .unwrap(),
        );
        assert!(again.already_admitted);
        assert_eq!(again.central_session_id, admitted.central_session_id);
        assert_eq!(std::fs::read_to_string(&token_file).unwrap(), token);
        assert_eq!(
            mac_a.mcp_tokens.authenticate(&token),
            McpTokenAuthOutcome::Authenticated(parent.clone())
        );
        admitted_chats.push((parent, admitted.central_session_id, token));
    }
    assert_eq!(
        mac_a
            .credentials
            .lock()
            .await
            .list_session_credentials()
            .await
            .unwrap()
            .iter()
            .filter(|row| HARNESS_CHATS
                .iter()
                .any(|(_, chat)| row.agent_session_id.as_str() == *chat))
            .count(),
        HARNESS_CHATS.len(),
        "re-admission must not duplicate credentials"
    );

    // An admitted chat starts a delegate on another Mac through Central.
    let (claude_parent, claude_central_id, claude_token) = admitted_chats.get(1).unwrap().clone();
    let (status, body) = post_mcp_http(
        mac_a.mcp_addr,
        Some(&claude_token),
        &create_call(
            "019a0000-0000-7000-8000-000000003201",
            &stack.mac_b,
            &claude_parent,
            true,
        ),
    )
    .await;
    assert_eq!(status, 200, "cross-Mac create: {body}");
    assert!(body.contains("remote-claude-"), "cross-Mac create: {body}");
    let delegates = delegates_of(&stack, &claude_central_id).await;
    assert!(
        delegates
            .iter()
            .any(|(machine, _)| machine == stack.mac_b.machine_id.as_str()),
        "Central must record the Mac B delegate under the admitted parent: {delegates:?}"
    );

    // The CLI's own path (`agent-collaboration conversation create --target-machine-id`):
    // the directly opened Cursor chat loads its token file through the same reader the CLI
    // uses, connects to this Mac's owner socket and asks for a delegate on Mac B.
    let (cursor_parent, cursor_central_id, _) = admitted_chats.get(3).unwrap().clone();
    let cursor_token = InteractiveSessionTokenFiles::new(&mac_a.router_root)
        .read(&String::from(cursor_parent.session_id.clone()))
        .unwrap()
        .unwrap();
    let outcome = collaboration_client::ConversationClient::create_on_machine(
        &collaboration_client::CollaborationAccess::api_with_bearer_token(
            &mac_a.service_directory,
            cursor_token,
        ),
        collaboration_client::ConversationCreateInput {
            operation_id: OperationId::try_from("019a0000-0000-7000-8000-000000003202".to_owned())
                .unwrap(),
            endpoint: EndpointRef {
                service_id: mac_a.endpoint.service_id.clone(),
                endpoint_id: EndpointId::try_from("claude-local".to_owned()).unwrap(),
            },
            working_directory: stack.mac_b.root.path().to_owned(),
            access: collaboration_protocol::RouterAccess::WorkspaceWrite,
            created_by: collaboration_client::ConversationActor::Session(cursor_parent.clone()),
            approver: None,
            generation: None,
            model: None,
            mode: Some("acceptEdits".to_owned()),
            effort: None,
            fast: None,
            fork: None,
            root_message_id: None,
            work_roots: Vec::new(),
        },
        stack.mac_b.machine_id.as_str(),
        std::time::Duration::from_secs(300),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            outcome,
            collaboration_protocol::ConversationCreateOutcome::Created { .. }
        ),
        "CLI-path cross-Mac create: {outcome:?}"
    );
    assert!(
        delegates_of(&stack, &cursor_central_id)
            .await
            .iter()
            .any(|(machine, _)| machine == stack.mac_b.machine_id.as_str()),
        "Central must record the Mac B delegate under the admitted Cursor parent"
    );

    // Host shutdown revokes the live registry but never unlinks admitted token files. While
    // the Host was down one chat's token file was lost and another's was made shared.
    mac_a.mcp_tokens.revoke_all();
    let files = InteractiveSessionTokenFiles::new(&mac_a.router_root);
    let (lost_chat, _, _) = admitted_chats.first().unwrap().clone();
    let (shared_chat, _, shared_token) = admitted_chats.get(3).unwrap().clone();
    let lost_id = String::from(lost_chat.session_id.clone());
    let shared_id = String::from(shared_chat.session_id.clone());
    std::fs::remove_file(files.path_for(&lost_id)).unwrap();
    std::fs::set_permissions(
        files.path_for(&shared_id),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();

    // The restarted Host re-binds the intact files and keeps every admitted chat
    // bearer-required, including the two whose files could not be used.
    let restarted_tokens = Arc::new(
        SessionMcpTokenRegistry::with_stdio_token_dir(
            mac_a
                .router_root
                .join("agent-communication")
                .join("mcp-tokens"),
        )
        .unwrap(),
    );
    let restarted = InteractiveSessionAdmissionService::new(
        mac_a.interactive_sessions.clone(),
        Arc::new(HostInteractiveSessionBearers::new(
            restarted_tokens.clone(),
            mac_a.router_root.clone(),
        )),
        mac_a.endpoint.service_id.clone(),
        tokio_util::sync::CancellationToken::new(),
    );
    let report = restarted.reload_bearers().await.unwrap();
    assert_eq!((report.rebound, report.missing), (2, 1));
    assert_eq!(
        report
            .refused
            .iter()
            .map(|(session, _)| session.clone())
            .collect::<Vec<_>>(),
        vec![shared_chat.clone()]
    );
    for (parent, _, token) in &admitted_chats {
        assert_eq!(
            mac_a.mcp_tokens.authenticate(token),
            McpTokenAuthOutcome::Rejected
        );
        assert!(
            restarted_tokens.session_requires_bearer_token(&parent.session_id),
            "an admitted chat must stay bearer-required after restart"
        );
        let expected = if *parent == lost_chat || *parent == shared_chat {
            McpTokenAuthOutcome::Rejected
        } else {
            McpTokenAuthOutcome::Authenticated(parent.clone())
        };
        assert_eq!(restarted_tokens.authenticate(token), expected);
    }
    // Over HTTP, on both endpoints, a bearerless call naming the chat whose file was lost
    // or the chat whose file was shared is refused before any tool runs.
    for (chat, path, tool) in [
        (
            &lost_id,
            collaboration_protocol::COORDINATION_MCP_PATH,
            "wake_list",
        ),
        (
            &shared_id,
            collaboration_protocol::COORDINATION_MCP_PATH,
            "wake_list",
        ),
        (
            &lost_id,
            collaboration_protocol::WORKSPACE_MCP_PATH,
            "workspace_list",
        ),
        (
            &shared_id,
            collaboration_protocol::WORKSPACE_MCP_PATH,
            "workspace_list",
        ),
    ] {
        let answer = mac_a
            .mcp_call_with_tokens(
                restarted_tokens.clone(),
                path,
                None,
                tool,
                json!({"callerSessionId": chat, "includeArchived": false,
                    "cursor": {"order": "oldestFirst", "position": null}, "limit": 20}),
            )
            .await;
        assert!(
            answer.to_string().contains("authenticationRequired"),
            "{path} {tool} naming {chat}: {answer}"
        );
    }

    // Re-admitting the chat whose file was lost writes and binds a fresh token.
    let readmit = |session_id: &str, harness: &str| InteractiveAdmissionInput {
        session_id: session_id.to_owned(),
        workspace_id: stack.workspace_a.as_str().to_owned(),
        harness: Some(harness.to_owned()),
    };
    let repaired = AdmittedSessionSummary::from(
        restarted
            .admit(readmit(&lost_id, "antigravity"))
            .await
            .unwrap(),
    );
    assert!(repaired.already_admitted);
    let fresh = std::fs::read_to_string(files.path_for(&lost_id)).unwrap();
    assert_eq!(
        restarted_tokens.authenticate(&fresh),
        McpTokenAuthOutcome::Authenticated(lost_chat)
    );

    // A refused admission that leaves no credential lifts the requirement it added; one
    // refused for a chat that holds a credential keeps it.
    let other_workspace = "019f0000-0000-7000-8000-0000000000ff";
    let refused_new = restarted
        .admit(InteractiveAdmissionInput {
            session_id: "never-registered-chat".to_owned(),
            workspace_id: other_workspace.to_owned(),
            harness: Some("codex".to_owned()),
        })
        .await;
    assert!(
        refused_new.is_err(),
        "Central must refuse an unallowed workspace"
    );
    assert!(!restarted_tokens.session_requires_bearer_token(
        &SessionId::try_from("never-registered-chat".to_owned()).unwrap()
    ));
    let refused_existing = restarted
        .admit(InteractiveAdmissionInput {
            session_id: lost_id.clone(),
            workspace_id: other_workspace.to_owned(),
            harness: Some("antigravity".to_owned()),
        })
        .await
        .unwrap_err();
    assert!(
        refused_existing
            .to_string()
            .contains("already admitted to workspace"),
        "{refused_existing}"
    );
    assert!(
        restarted_tokens
            .session_requires_bearer_token(&SessionId::try_from(lost_id.clone()).unwrap())
    );

    // A shared file is refused, never overwritten, and the chat stays bearer-required;
    // removing the bad file and admitting again repairs it.
    let refused = restarted
        .admit(readmit(&shared_id, "cursor"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            refused,
            switchboard_session_registration::InteractiveAdmissionRefusal::BearerFile(_)
        ),
        "{refused}"
    );
    // The repair names exactly the refused file, not the directory or the Router root.
    assert!(
        refused.to_string().contains(&format!(
            "Remove {}, then run `codex-router session admit` again",
            files.path_for(&shared_id).display()
        )),
        "{refused}"
    );
    assert_eq!(
        std::fs::read_to_string(files.path_for(&shared_id)).unwrap(),
        shared_token
    );
    assert!(restarted_tokens.session_requires_bearer_token(&shared_chat.session_id));
    std::fs::remove_file(files.path_for(&shared_id)).unwrap();
    restarted
        .admit(readmit(&shared_id, "cursor"))
        .await
        .unwrap();
    let replaced = std::fs::read_to_string(files.path_for(&shared_id)).unwrap();
    assert_ne!(replaced, shared_token);
    assert_eq!(
        restarted_tokens.authenticate(&replaced),
        McpTokenAuthOutcome::Authenticated(shared_chat)
    );

    // A shared token directory is fixed in place: the repair says so, not "remove the file".
    std::fs::remove_file(files.path_for(&lost_id)).unwrap();
    std::fs::set_permissions(files.directory(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let refused_directory = restarted
        .admit(readmit(&lost_id, "antigravity"))
        .await
        .unwrap_err();
    assert!(
        refused_directory.to_string().contains(&format!(
            "Make {} a real directory owned by you with mode 0700",
            files.directory().display()
        )),
        "{refused_directory}"
    );
    std::fs::set_permissions(files.directory(), std::fs::Permissions::from_mode(0o700)).unwrap();

    stack.close().await;
}
