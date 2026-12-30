//! Verifies M2: unproven `conversation_create` and `conversation_create_and_prompt` fail closed
//! with `authenticationRequired` on BOTH LoopbackTcp and OwnerUnixSocket regardless of whether
//! the Central registrar is absent or installed with its link disconnected.

use std::sync::Arc;

use acp_client_runtime::{McpHttpServer, ProviderModelPicker};
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_mcp::{
    CollaborationApiConfig, CollaborationApiListener, FixedRouterExecutableRelation,
    collaboration_api_router, serve_collaboration_api,
};
use collaboration_protocol::{RouterExecutableRelation, SessionRef};
use collaboration_service::{ApplicationFixture, SessionMcpTokenRegistry};
use router_clock::ManualClock;
use serde_json::json;
use switchboard_message_system::{
    MessageSystemStatus,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use super::super::{
    authenticated_create_intake_fixture::{
        claude_binding, endpoint_description, peer_launch, post_mcp_http, post_mcp_unix,
    },
    tests::fixture_session_key_custody,
};
use crate::{ExternalProviderRuntime, ExternalProviderSupervisor};

async fn assert_unproven_create_refused_on_both_listeners(install_disconnected_registrar: bool) {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
    let host_root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("host root");
    let capture_path = host_root.path().join("acp-capture.jsonl");
    let binding = claude_binding(
        "019c0000-0000-7000-8000-00000000d001",
        "019c0000-0000-7000-8000-00000000d002",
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

    let mut central_and_mac = None;
    if install_disconnected_registrar {
        let mut central = start_session_link_fixture(clock.clone())
            .await
            .expect("central fixture");
        let central_ref = &central;
        let enrolled = EnrolledFixtureMac::enroll(
            central.root_path(),
            "unproven-disconnected",
            clock.clone(),
            central.organization_id.as_str().parse().expect("org id"),
            |machine| async move {
                let (enrollment, token) = central_ref
                    .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf99")
                    .await
                    .expect("grant machine");
                (
                    enrollment.parse().expect("enrollment id"),
                    switchboard_machine_enrollment::SecretValue::new(token).expect("secret"),
                )
            },
        )
        .await;
        let dial = switchboard_central_link::DialAddress::test_loopback(
            &central
                .url(central.organization_id.as_str())
                .replacen("http://", "ws://", 1),
        )
        .expect("dial");
        let mac = enrolled
            .start(
                dial,
                clock.clone(),
                Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
                None,
            )
            .await;
        let custody = fixture_session_key_custody(enrolled.root());
        let credentials = Arc::new(tokio::sync::Mutex::new(
            switchboard_credentials_store::CredentialsStore::open_in_directory(host_root.path())
                .await
                .expect("credentials store"),
        ));
        supervisor.require_central_start_authority(
            store.clone(),
            mac.system.central_calls(),
            custody,
            credentials,
            host_root.path(),
        );
        // Disconnect the Central link so the installed registrar is actively offline.
        central.interrupt_link().await.expect("interrupt link");
        let mut status = mac.system.status();
        status
            .wait_for(|sample| sample.status == MessageSystemStatus::Connecting)
            .await
            .expect("link disconnected");
        central_and_mac = Some((central, mac));
    }

    let application = ApplicationFixture::new(
        &String::from(binding.endpoint.service_id.clone()),
        &String::from(binding.generation.service_epoch.clone()),
    )
    .expect("app fixture")
    .with_clock(clock)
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
        mcp_token_authenticator: Some(mcp_tokens),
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

    let fake_session = SessionRef {
        endpoint: binding.endpoint.clone(),
        session_id: "unproven-session".to_owned().try_into().expect("sid"),
    };
    let create_args = |op_id: &str| {
        json!({
            "operationId": op_id,
            "endpoint": {
                "serviceId": binding.endpoint.service_id,
                "endpointId": binding.endpoint.endpoint_id,
            },
            "workingDirectory": host_root.path().display().to_string(),
            "access": "workspace-write",
            "mode": "plan",
            "createdBy": {
                "endpoint": {
                    "serviceId": fake_session.endpoint.service_id,
                    "endpointId": fake_session.endpoint.endpoint_id,
                },
                "sessionId": fake_session.session_id,
            },
        })
    };
    let create_and_prompt_args = |op_id: &str| {
        json!({
            "create": create_args(op_id),
            "message": { "kind": "humanUser", "text": "hello" },
        })
    };

    // The MCP client needs the TLS provider every process entry installs first.
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
    let http_client = reqwest::Client::new();
    for (tool, op_id, args) in [
        (
            "conversation_create",
            "019c0000-0000-7000-8000-00000000d101",
            create_args("019c0000-0000-7000-8000-00000000d101"),
        ),
        (
            "conversation_create_and_prompt",
            "019c0000-0000-7000-8000-00000000d102",
            create_and_prompt_args("019c0000-0000-7000-8000-00000000d102"),
        ),
    ] {
        let (status, body) = post_mcp_http(&http_client, &mcp_session_url, None, tool, args).await;
        assert_eq!(status, 200, "tcp {tool} ({op_id}): {body}");
        assert!(
            body.to_string().contains("authenticationRequired"),
            "tcp {tool} (registrar={install_disconnected_registrar}) must fail closed: {body}"
        );
    }

    for (tool, op_id, args) in [
        (
            "conversation_create",
            "019c0000-0000-7000-8000-00000000d103",
            create_args("019c0000-0000-7000-8000-00000000d103"),
        ),
        (
            "conversation_create_and_prompt",
            "019c0000-0000-7000-8000-00000000d104",
            create_and_prompt_args("019c0000-0000-7000-8000-00000000d104"),
        ),
    ] {
        let (status, body) = post_mcp_unix(&unix_socket_path, tool, args).await;
        assert_eq!(status, 200, "unix {tool} ({op_id}): {body}");
        assert!(
            body.to_string().contains("authenticationRequired"),
            "unix {tool} (registrar={install_disconnected_registrar}) must fail closed: {body}"
        );
    }

    // Direct `ProviderConversationBackend::create` without Central admission MUST also fail closed.
    let direct_err = collaboration_contracts::ProviderConversationBackend::create(
        supervisor.as_ref(),
        collaboration_protocol::ConversationCreateRequest {
            session_kind: None,
            operation_id: "019c0000-0000-7000-8000-00000000d105"
                .to_owned()
                .try_into()
                .expect("op"),
            endpoint: binding.endpoint.clone(),
            generation: None,
            working_directory: host_root
                .path()
                .display()
                .to_string()
                .try_into()
                .expect("cwd"),
            created_by: collaboration_protocol::ProviderIdentity::Session(fake_session.clone()),
            approver: collaboration_protocol::ProviderIdentity::Session(fake_session),
            requested_policy: collaboration_protocol::ProviderRequestedPolicy {
                access: collaboration_protocol::RouterAccess::WorkspaceWrite,
            },
            settings: None,
            work_roots: Vec::new(),
            target_machine_id: None,
            full_access_approval_id: None,
        },
    )
    .await
    .expect_err("direct unproven backend.create must fail closed");
    let expected_kind = if install_disconnected_registrar {
        collaboration_protocol::ConversationOperationFailureKind::Unavailable
    } else {
        collaboration_protocol::ConversationOperationFailureKind::AuthenticationRequired
    };
    assert_eq!(direct_err.kind, expected_kind);

    assert!(
        !capture_path.exists(),
        "unproven create ingress must NEVER spawn an ACP session (registrar={install_disconnected_registrar})"
    );

    shutdown.cancel();
    let _ = tcp_task.await;
    let _ = unix_task.await;
    supervisor.shutdown().await.expect("shutdown supervisor");
    if let Some((central, mac)) = central_and_mac {
        let _ = mac.system.close().await;
        central.close().await.expect("close central");
    }
}

#[tokio::test]
async fn unproven_managed_create_fails_closed_without_registrar_on_tcp_and_unix() {
    assert_unproven_create_refused_on_both_listeners(false).await;
}

#[tokio::test]
async fn unproven_managed_create_fails_closed_with_disconnected_registrar_on_tcp_and_unix() {
    assert_unproven_create_refused_on_both_listeners(true).await;
}
