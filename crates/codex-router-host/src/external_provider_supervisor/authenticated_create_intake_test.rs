//! Full in-process Tokio Central + enrolled Mac + real `ExternalProviderSupervisor` + real
//! `CollaborationApiRouter` (loopback HTTP AND owner Unix socket) + scripted ACP peer proof for
//! Wave 1 Part 2 (authenticated same-Mac `create_admitted()` start intake).

use std::sync::Arc;

use acp_client_runtime::{McpHttpServer, ProviderModelPicker};
use codex_router_secret_store::session_secret_sealer::{SessionSecretContext, SessionSecretSealer};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_contracts::{
    McpTokenAuthOutcome, ProviderConversationBackend, SessionMcpTokenAuthenticator,
};
use collaboration_mcp::{
    CollaborationApiConfig, CollaborationApiListener, FixedRouterExecutableRelation,
    collaboration_api_router, serve_collaboration_api,
};
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess, RouterExecutableRelation,
    SessionRef,
};
use collaboration_service::{ApplicationFixture, SessionMcpTokenRegistry};
use router_clock::ManualClock;
use serde_json::json;
use switchboard_message_system::test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient};
use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderRegistrationState;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use super::{
    authenticated_create_intake_fixture::{
        captured_tokens, claude_binding, endpoint_description, peer_launch, post_mcp_http,
        post_mcp_unix,
    },
    tests::fixture_session_key_custody,
};
#[path = "unproven_create_ingress_test.rs"]
mod unproven_create_ingress_tests;

use crate::{ExternalProviderRuntime, ExternalProviderSupervisor};

#[tokio::test]
async fn live_parent_creates_delegate_via_create_admitted_and_fail_closed_guards_hold() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
    let central = start_session_link_fixture(clock.clone())
        .await
        .expect("central fixture");
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-intake",
        clock.clone(),
        central.organization_id.as_str().parse().expect("org id"),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf91")
                .await
                .expect("grant machine");
            (
                enrollment.parse().expect("enrollment id"),
                switchboard_machine_enrollment::SecretValue::new(token).expect("secret"),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .expect("allow session workspace");
    let dial = switchboard_central_link::DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .expect("loopback dial address");
    let mac = enrolled
        .start(
            dial,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;

    let host_root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("host root");
    let capture_path = host_root.path().join("acp-capture.jsonl");
    let binding = claude_binding(
        "019c0000-0000-7000-8000-00000000a001",
        "019c0000-0000-7000-8000-00000000a002",
    );
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&host_root.path().join("provider.sqlite"))
            .await
            .expect("provider store"),
    ));
    let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        crate::provider_test_support::registration_scope(store.clone()),
    ));
    let tcp_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind tcp");
    let tcp_addr = tcp_listener.local_addr().expect("tcp addr");
    let mcp_session_url = format!("http://{tcp_addr}/mcp/session");
    let hub_endpoint = serde_json::to_value(&binding.endpoint)
        .and_then(serde_json::from_value)
        .expect("hub endpoint");
    let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch(&capture_path),
        ProviderModelPicker::Standard,
        vec![McpHttpServer::new(
            "router-session",
            mcp_session_url.clone(),
        )],
        hub.clone(),
        hub_endpoint,
        Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
            acp_provider_adapters::ClaudeSkillSource::Annotated,
        )),
        clock.clone(),
    )
    .await
    .expect("initialize provider");
    let mcp_tokens = Arc::new(SessionMcpTokenRegistry::new());
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new_with_mcp_tokens(
            vec![runtime.into_binding(binding.clone())],
            store.clone(),
            Some(hub),
            None,
            clock.clone(),
            mcp_tokens.clone(),
        )
        .expect("supervisor"),
    );
    let custody = fixture_session_key_custody(enrolled.root());
    let credentials = Arc::new(tokio::sync::Mutex::new(
        switchboard_credentials_store::CredentialsStore::open_in_directory(host_root.path())
            .await
            .expect("credentials store"),
    ));
    supervisor.require_central_start_authority(
        store.clone(),
        mac.system.central_calls(),
        custody.clone(),
        credentials.clone(),
        host_root.path(),
    );
    supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;

    let application = ApplicationFixture::new(
        &String::from(binding.endpoint.service_id.clone()),
        &String::from(binding.generation.service_epoch.clone()),
    )
    .expect("app fixture")
    .with_clock(clock.clone())
    .with_provider_conversation_backend(supervisor.clone())
    .with_endpoints(vec![endpoint_description(&binding)])
    .expect("publish endpoint")
    .build();

    let shutdown = CancellationToken::new();
    let api_config = CollaborationApiConfig {
        application,
        service_directory: host_root.path().to_path_buf(),
        native_definitions: None,
        router_executable_check: Arc::new(FixedRouterExecutableRelation(
            RouterExecutableRelation::Match,
        )),
        mcp_token_authenticator: Some(mcp_tokens.clone()),
        session_read: None,
        concurrent_requests: 32,
        shutdown: shutdown.clone(),
    };
    let tcp_router = collaboration_api_router(
        &api_config,
        CollaborationApiListener::LoopbackTcp {
            allow_switchboard_ticket: true,
            address: tcp_addr,
        },
    );
    let tcp_task = tokio::spawn(serve_collaboration_api(
        tcp_listener,
        tcp_router,
        shutdown.clone(),
    ));
    let unix_socket_path = host_root.path().join("owner.sock");
    let unix_listener =
        tokio::net::UnixListener::bind(&unix_socket_path).expect("bind owner unix socket");
    let unix_router = collaboration_api_router(&api_config, CollaborationApiListener::UnixSocket);
    let unix_task = tokio::spawn(serve_collaboration_api(
        unix_listener,
        unix_router,
        shutdown.clone(),
    ));

    // Step 1: Bootstrap one registered live Parent session via Operator admission.
    let operator: ProviderIdentity =
        serde_json::from_value(json!({ "humanId": "bootstrap-operator" })).expect("operator");
    let parent_op =
        OperationId::try_from("019c0000-0000-7000-8000-00000000b001".to_owned()).expect("op");
    let parent_req = ConversationCreateRequest {
        session_kind: None,
        operation_id: parent_op.clone(),
        endpoint: binding.endpoint.clone(),
        generation: None,
        working_directory: ProviderWorkingDirectory::try_from(
            host_root.path().display().to_string(),
        )
        .expect("cwd"),
        created_by: operator.clone(),
        approver: operator,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("plan".to_owned()),
            ..Default::default()
        }),
        work_roots: Vec::new(),

        target_machine_id: None,
        full_access_approval_id: None,
    };
    let workspace_id: collaboration_protocol::WorkspaceId =
        SESSION_WORKSPACE.parse().expect("workspace id");
    let admitted_parent = supervisor
        .services
        .central_start_admission
        .get()
        .expect("registrar")
        .admit_fixture_start(
            parent_req,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(workspace_id.clone()),
            },
        )
        .unwrap_or_else(|error| panic!("admit parent: {}", error.message()));
    supervisor
        .create_admitted(admitted_parent)
        .await
        .expect("create parent");
    let parent_wait = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: parent_op,
            timeout_seconds: 15.try_into().expect("timeout"),
        })
        .await
        .expect("wait parent");
    let parent_session = match parent_wait.output {
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } => target,
        other => panic!("expected parent Created settlement, got {other:?}"),
    };
    let parent_central_id = match store
        .lock()
        .await
        .provider_registration_state(&parent_session)
        .await
        .expect("parent state")
    {
        Some(ProviderRegistrationState::Registered { binding, .. }) => binding.central_session_id,
        other => panic!("expected registered parent, got {other:?}"),
    };
    let tokens_after_parent = captured_tokens(&capture_path);
    assert_eq!(tokens_after_parent.len(), 1);
    let parent_token = tokens_after_parent[0].1.clone();
    assert_eq!(
        mcp_tokens.authenticate(&parent_token),
        McpTokenAuthOutcome::Authenticated(parent_session.clone())
    );

    let http = reqwest::Client::new();
    let endpoint_json = serde_json::to_value(&binding.endpoint).expect("endpoint json");
    let parent_json = serde_json::to_value(&parent_session).expect("parent json");
    let cwd_str = host_root.path().display().to_string();

    // Step 2: Live Parent creates a Delegate automatically via MCP `conversation_create`
    // presenting its bound Hop 1 Bearer token (omitting workspaceId to inherit parent's).
    let (status, delegate_reply) = post_mcp_http(
        &http,
        &mcp_session_url,
        Some(&parent_token),
        "conversation_create",
        json!({
            "operationId": "019c0000-0000-7000-8000-00000000b002",
            "endpoint": endpoint_json,
            "workingDirectory": cwd_str,
            "access": "write-restricted",
            "createdBy": parent_json,
            "mode": "plan",
        }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK);
    let delegate_structured = &delegate_reply["result"]["structuredContent"];
    assert_eq!(
        delegate_structured["kind"],
        json!("created"),
        "live parent must create delegate automatically: {delegate_reply}"
    );
    let delegate_session: SessionRef =
        serde_json::from_value(delegate_structured["target"].clone()).expect("delegate SessionRef");
    assert_ne!(delegate_session, parent_session);

    // Verify Central registered the delegate under parent's workspace and sealed its secret on Mac.
    let (delegate_attachment, delegate_binding) = match store
        .lock()
        .await
        .provider_registration_state(&delegate_session)
        .await
        .expect("delegate state")
    {
        Some(ProviderRegistrationState::Registered {
            attachment,
            binding,
        }) => (attachment, binding),
        other => panic!("expected registered delegate, got {other:?}"),
    };
    assert_eq!(delegate_attachment.workspace_id, workspace_id);
    assert_ne!(delegate_binding.central_session_id, parent_central_id);
    let sealer = SessionSecretSealer::load(&custody)
        .await
        .expect("load sealer");
    let context = SessionSecretContext::new(
        delegate_attachment.machine_id.as_str(),
        delegate_attachment.enrollment_id.as_str(),
        &String::from(delegate_session.session_id.clone()),
        delegate_binding.central_session_id.as_str(),
    )
    .expect("secret context");
    let delegate_credential = credentials
        .lock()
        .await
        .lookup_session_credential_by_central_id(&delegate_binding.central_session_id)
        .await
        .expect("lookup delegate credential")
        .expect("delegate credential must be stored in credentials.sqlite");
    let _opened_delegate_secret = sealer
        .open(&context, delegate_credential.sealed_secret())
        .expect("delegate secret must unseal cleanly from Keychain custody");

    // Verify delegate received its own distinct Hop 1 MCP bearer token and authenticates MCP.
    let tokens_after_delegate = captured_tokens(&capture_path);
    assert_eq!(tokens_after_delegate.len(), 2);
    let delegate_token = tokens_after_delegate[1].1.clone();
    assert_ne!(delegate_token, parent_token);
    assert_eq!(
        mcp_tokens.authenticate(&delegate_token),
        McpTokenAuthOutcome::Authenticated(delegate_session.clone())
    );
    let (auth_status, endpoints_reply) = post_mcp_http(
        &http,
        &mcp_session_url,
        Some(&delegate_token),
        "endpoints_list",
        json!({}),
    )
    .await;
    assert_eq!(auth_status, reqwest::StatusCode::OK);
    assert_ne!(
        endpoints_reply["result"]["isError"],
        json!(true),
        "delegate bearer token must authenticate MCP endpoints_list: {endpoints_reply}"
    );
    assert!(
        endpoints_reply["result"]["structuredContent"]["endpoints"]
            .as_array()
            .is_some_and(|endpoints| !endpoints.is_empty())
    );

    // Step 3: depth one can launch a child, but that child cannot launch another.
    let delegate_json = serde_json::to_value(&delegate_session).expect("delegate json");
    let (sub_status, sub_reply) = post_mcp_http(
        &http,
        &mcp_session_url,
        Some(&delegate_token),
        "conversation_create",
        json!({
            "operationId": "019c0000-0000-7000-8000-00000000b003",
            "endpoint": endpoint_json,
            "workingDirectory": cwd_str,
            "access": "write-restricted",
            "createdBy": delegate_json,
            "mode": "plan",
        }),
    )
    .await;
    assert_eq!(sub_status, reqwest::StatusCode::OK);
    let nested = &sub_reply["result"]["structuredContent"];
    assert_eq!(nested["kind"], json!("created"), "{sub_reply}");
    let tokens_after_nested = captured_tokens(&capture_path);
    assert_eq!(tokens_after_nested.len(), 3);
    let (status, refused) = post_mcp_http(
        &http,
        &mcp_session_url,
        Some(&tokens_after_nested[2].1),
        "conversation_create",
        json!({
            "operationId": "019c0000-0000-7000-8000-00000000b009",
            "endpoint": endpoint_json, "workingDirectory": cwd_str,
            "access": "write-restricted", "createdBy": nested["target"], "mode": "plan",
        }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(refused["result"]["isError"], json!(true));
    assert_eq!(
        refused["result"]["structuredContent"]["kind"],
        json!("creatorNotAllowed"),
        "{refused}"
    );
    assert_eq!(
        refused["result"]["structuredContent"]["effect"],
        json!("none")
    );
    assert!(captured_tokens(&capture_path) == tokens_after_nested);

    // Step 4: Live Parent requesting `mode: "bypassPermissions"` is refused fail-closed BEFORE launch.
    let (bypass_status, bypass_reply) = post_mcp_http(
        &http,
        &mcp_session_url,
        Some(&parent_token),
        "conversation_create",
        json!({
            "operationId": "019c0000-0000-7000-8000-00000000b004",
            "endpoint": endpoint_json,
            "workingDirectory": cwd_str,
            "access": "write-restricted",
            "createdBy": parent_json,
            "mode": "bypassPermissions",
        }),
    )
    .await;
    assert_eq!(bypass_status, reqwest::StatusCode::OK);
    assert_eq!(bypass_reply["result"]["isError"], json!(true));
    assert_eq!(
        bypass_reply["result"]["structuredContent"]["kind"],
        json!("authenticationRequired"),
        "bypassPermissions must fail closed with authenticationRequired: {bypass_reply}"
    );

    // Step 5: Live Parent spoofing `createdBy` (human actor or different session) is refused fail-closed.
    for (op_id, spoofed_creator) in [
        (
            "019c0000-0000-7000-8000-00000000b005",
            json!({ "kind": "human", "humanId": "spoofed-owner" }),
        ),
        (
            "019c0000-0000-7000-8000-00000000b006",
            delegate_json.clone(),
        ),
    ] {
        let (spoof_status, spoof_reply) = post_mcp_http(
            &http,
            &mcp_session_url,
            Some(&parent_token),
            "conversation_create",
            json!({
                "operationId": op_id,
                "endpoint": endpoint_json,
                "workingDirectory": cwd_str,
                "access": "write-restricted",
                "createdBy": spoofed_creator,
                "mode": "plan",
            }),
        )
        .await;
        assert_eq!(spoof_status, reqwest::StatusCode::OK);
        assert_eq!(spoof_reply["result"]["isError"], json!(true));
        assert_eq!(
            spoof_reply["result"]["structuredContent"]["kind"],
            json!("authenticationRequired"),
            "spoofed createdBy must fail closed with authenticationRequired: {spoof_reply}"
        );
    }

    // Step 6: Unproven callers on BOTH Loopback HTTP AND Owner Unix Socket fail closed.
    let (unproven_http_status, unproven_http_reply) = post_mcp_http(
        &http,
        &mcp_session_url,
        None,
        "conversation_create",
        json!({
            "operationId": "019c0000-0000-7000-8000-00000000b007",
            "endpoint": endpoint_json,
            "workingDirectory": cwd_str,
            "access": "write-restricted",
            "createdBy": parent_json,
            "mode": "plan",
        }),
    )
    .await;
    assert_eq!(unproven_http_status, reqwest::StatusCode::OK);
    assert_eq!(unproven_http_reply["result"]["isError"], json!(true));
    assert_eq!(
        unproven_http_reply["result"]["structuredContent"]["kind"],
        json!("authenticationRequired"),
        "unproven loopback HTTP create must fail closed: {unproven_http_reply}"
    );

    let (unproven_unix_status, unproven_unix_reply) = post_mcp_unix(
        &unix_socket_path,
        "conversation_create",
        json!({
            "operationId": "019c0000-0000-7000-8000-00000000b008",
            "endpoint": endpoint_json,
            "workingDirectory": cwd_str,
            "access": "write-restricted",
            "createdBy": { "kind": "human", "humanId": "local-socket-caller" },
            "mode": "plan",
        }),
    )
    .await;
    assert_eq!(unproven_unix_status, 200);
    assert_eq!(unproven_unix_reply["result"]["isError"], json!(true));
    assert_eq!(
        unproven_unix_reply["result"]["structuredContent"]["kind"],
        json!("authenticationRequired"),
        "unproven owner Unix socket create must fail closed with ZERO local-socket shortcut: {unproven_unix_reply}"
    );
    assert_eq!(
        captured_tokens(&capture_path).len(),
        3,
        "bypassPermissions, spoofed createdBy, and unproven HTTP/Unix starts must never launch an ACP session"
    );

    shutdown.cancel();
    let _ = tcp_task.await;
    let _ = unix_task.await;
    supervisor.shutdown().await.expect("supervisor shutdown");
    let _ = mac.system.close().await;
    drop(central);
}
