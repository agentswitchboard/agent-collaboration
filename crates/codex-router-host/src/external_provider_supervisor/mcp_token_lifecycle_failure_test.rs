//! Verifies immediate Hop 1 token revocation on create failure with retained session
//! and on restore (`session/load`) failure (M2).

use std::sync::Arc;

use acp_client_runtime::{McpHttpServer, ProviderModelPicker};
use collaboration_contracts::{
    McpTokenAuthOutcome, ProviderConversationBackend, SessionMcpTokenAuthenticator,
};
use collaboration_protocol::{
    ConversationLoadRequest, ConversationOperationWaitRequest, OperationId, ProviderCapabilities,
    ProviderCapability, ProviderCapabilityEvidence, ProviderCapabilityName,
    ProviderCapabilityStatus, ProviderRequestedPolicy, ProviderRequestedSettings,
    ProviderWorkingDirectory, RouterAccess,
};
use collaboration_service::SessionMcpTokenRegistry;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

use super::{
    ExternalProviderRuntime, ExternalProviderSupervisor, binding_identity, caller_identity,
    create_request, peer_launch_with_behavior,
};

#[tokio::test]
async fn create_failure_with_retained_session_and_restore_failure_immediately_revoke_hop1_tokens() {
    let root = tempfile::tempdir().expect("tempdir");
    let token_dir = root.path().join("mcp-tokens");
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let store_path = root.path().join("ops.sqlite");
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&store_path)
            .await
            .expect("store"),
    ));
    let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        crate::provider_test_support::registration_scope(store.clone()),
    ));
    let mut identity = binding_identity(
        "019c0000-0000-7000-8000-000000000301",
        "019c0000-0000-7000-8000-000000000302",
    );
    identity.capabilities = ProviderCapabilities::try_from(vec![
        ProviderCapability {
            name: ProviderCapabilityName::Create,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
        ProviderCapability {
            name: ProviderCapabilityName::Load,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
    ])
    .expect("capabilities");
    let stdio_server = McpHttpServer::new("router-session", "http://127.0.0.1:41971/mcp/session")
        .with_stdio_bridge(acp_client_runtime::McpStdioBridge {
            executable: "/usr/local/bin/codex-router".into(),
            arguments: vec!["mcp-stdio-bridge".to_owned()],
        });

    // Part A: Create fails with a retained session (invalid requested mode) -> pending token MUST be revoked immediately.
    let create_capture = root.path().join("fail-create.jsonl");
    let runtime_create = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch_with_behavior(&create_capture, false, "fail-create"),
        ProviderModelPicker::Standard,
        vec![stdio_server.clone()],
        hub.clone(),
        serde_json::to_value(&identity.endpoint)
            .and_then(serde_json::from_value)
            .expect("hub endpoint"),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("initialize fail-create runtime");
    let tokens_create = Arc::new(
        SessionMcpTokenRegistry::with_stdio_token_dir(token_dir.clone()).expect("token registry"),
    );
    let sup_create = ExternalProviderSupervisor::new_with_mcp_tokens(
        vec![runtime_create.into_binding(identity.clone())],
        store.clone(),
        Some(hub.clone()),
        None,
        clock.clone(),
        tokens_create.clone(),
    )
    .expect("supervisor");
    sup_create.enable_unregistered_create_for_test();
    let op_fail =
        OperationId::try_from("019c0000-0000-7000-8000-000000000311".to_owned()).expect("op");
    let mut bad_mode_req = create_request(identity.endpoint.clone(), op_fail.as_str(), root.path());
    bad_mode_req.settings = Some(ProviderRequestedSettings {
        mode: Some("nonexistent-mode".to_owned()),
        ..Default::default()
    });
    sup_create.create(bad_mode_req).await.expect("admit create");
    let waited = sup_create
        .wait(ConversationOperationWaitRequest {
            operation_id: op_fail,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await;
    assert!(
        waited.is_err(),
        "expected failed create operation with retained session, got {waited:?}"
    );
    let create_entry: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&create_capture)
            .expect("read capture")
            .lines()
            .next()
            .expect("line"),
    )
    .expect("json");
    let create_token = create_entry["token"].as_str().expect("captured token");
    let create_file = std::path::PathBuf::from(create_entry["tokenFile"].as_str().expect("file"));
    assert_eq!(
        tokens_create.authenticate(create_token),
        McpTokenAuthOutcome::Rejected,
        "failed create with retained session must NOT bind its Hop 1 token"
    );
    assert!(
        !create_file.exists(),
        "failed create must unlink its 0600 stdio token file immediately"
    );
    sup_create.shutdown().await.expect("shutdown create sup");

    // Part B: Seed a persisted session, restart supervisor, then fail `session/load` on the peer ->
    // freshly minted restore token MUST be revoked and its 0600 file unlinked immediately.
    let store_load = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("ops-load.sqlite"))
            .await
            .expect("load store"),
    ));
    let hub_load = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        crate::provider_test_support::registration_scope(store_load.clone()),
    ));
    let seed_capture = root.path().join("seed-load.jsonl");
    let runtime_seed = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch_with_behavior(&seed_capture, false, "fail-load"),
        ProviderModelPicker::Standard,
        vec![stdio_server.clone()],
        hub_load.clone(),
        serde_json::to_value(&identity.endpoint)
            .and_then(serde_json::from_value)
            .expect("hub endpoint"),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("initialize seed runtime");
    let tokens_seed = Arc::new(
        SessionMcpTokenRegistry::with_stdio_token_dir(token_dir.clone()).expect("token registry"),
    );
    let sup_seed = ExternalProviderSupervisor::new_with_mcp_tokens(
        vec![runtime_seed.into_binding(identity.clone())],
        store_load.clone(),
        Some(hub_load.clone()),
        None,
        clock.clone(),
        tokens_seed,
    )
    .expect("seed supervisor");
    sup_seed.enable_unregistered_create_for_test();
    let op_seed =
        OperationId::try_from("019c0000-0000-7000-8000-000000000312".to_owned()).expect("op");
    sup_seed
        .create(create_request(
            identity.endpoint.clone(),
            op_seed.as_str(),
            root.path(),
        ))
        .await
        .expect("admit seed create");
    let seeded = sup_seed
        .wait(ConversationOperationWaitRequest {
            operation_id: op_seed,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await
        .expect("seed create must succeed");
    let target = seeded.operation.target.expect("seeded session target");
    sup_seed.shutdown().await.expect("shutdown seed sup");

    let hub_after_restart = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        crate::provider_test_support::registration_scope(store_load.clone()),
    ));
    let load_capture = root.path().join("fail-load.jsonl");
    let runtime_load = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch_with_behavior(&load_capture, false, "fail-load"),
        ProviderModelPicker::Standard,
        vec![stdio_server],
        hub_after_restart.clone(),
        serde_json::to_value(&identity.endpoint)
            .and_then(serde_json::from_value)
            .expect("hub endpoint"),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("initialize fail-load runtime");
    let tokens_load =
        Arc::new(SessionMcpTokenRegistry::with_stdio_token_dir(token_dir).expect("token registry"));
    let sup_load = ExternalProviderSupervisor::new_with_mcp_tokens(
        vec![runtime_load.into_binding(identity.clone())],
        store_load,
        Some(hub_after_restart),
        None,
        clock,
        tokens_load.clone(),
    )
    .expect("supervisor");
    let op_load =
        OperationId::try_from("019c0000-0000-7000-8000-000000000313".to_owned()).expect("op");
    let caller = caller_identity();
    sup_load
        .load(ConversationLoadRequest {
            operation_id: op_load.clone(),
            target: target.clone(),
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .expect("cwd"),
            requested_by: caller.clone(),
            approver: caller,
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
        })
        .await
        .expect("admit load");
    let load_waited = sup_load
        .wait(ConversationOperationWaitRequest {
            operation_id: op_load,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await;
    let load_err = load_waited.expect_err("expected failed load operation");
    assert!(
        load_capture.exists(),
        "load should reach the ACP peer before failing; actual load error was: {load_err:?}"
    );
    let load_entry: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&load_capture)
            .expect("read load capture")
            .lines()
            .next()
            .expect("load line"),
    )
    .expect("json");
    let load_token = load_entry["token"]
        .as_str()
        .expect("captured restore token");
    let load_file = std::path::PathBuf::from(load_entry["tokenFile"].as_str().expect("file"));
    assert_eq!(
        tokens_load.authenticate(load_token),
        McpTokenAuthOutcome::Rejected,
        "restore failure must immediately revoke its freshly minted Hop 1 token"
    );
    assert!(
        !load_file.exists(),
        "restore failure must immediately unlink its 0600 stdio token file"
    );
    sup_load.shutdown().await.expect("shutdown load sup");
}

#[tokio::test]
async fn restore_activation_failure_after_wire_load_immediately_revokes_hop1_token() {
    let root = tempfile::tempdir().expect("tempdir");
    let token_dir = root.path().join("mcp-tokens");
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let mut identity = binding_identity(
        "019c0000-0000-7000-8000-000000000401",
        "019c0000-0000-7000-8000-000000000402",
    );
    identity.capabilities = ProviderCapabilities::try_from(vec![
        ProviderCapability {
            name: ProviderCapabilityName::Create,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
        ProviderCapability {
            name: ProviderCapabilityName::Load,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
    ])
    .expect("capabilities");
    let stdio_server = McpHttpServer::new("router-session", "http://127.0.0.1:41971/mcp/session")
        .with_stdio_bridge(acp_client_runtime::McpStdioBridge {
            executable: "/usr/local/bin/codex-router".into(),
            arguments: vec!["mcp-stdio-bridge".to_owned()],
        });

    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("ops-activation.sqlite"))
            .await
            .expect("store"),
    ));
    let hub_seed = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        crate::provider_test_support::registration_scope(store.clone()),
    ));
    let seed_capture = root.path().join("seed-activation.jsonl");
    let runtime_seed = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch_with_behavior(&seed_capture, false, "fail-restore-activation"),
        ProviderModelPicker::Standard,
        vec![stdio_server.clone()],
        hub_seed.clone(),
        serde_json::to_value(&identity.endpoint)
            .and_then(serde_json::from_value)
            .expect("hub endpoint"),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("initialize seed runtime");
    let tokens_seed = Arc::new(
        SessionMcpTokenRegistry::with_stdio_token_dir(token_dir.clone()).expect("token registry"),
    );
    let sup_seed = ExternalProviderSupervisor::new_with_mcp_tokens(
        vec![runtime_seed.into_binding(identity.clone())],
        store.clone(),
        Some(hub_seed),
        None,
        clock.clone(),
        tokens_seed,
    )
    .expect("seed supervisor");
    sup_seed.enable_unregistered_create_for_test();
    let op_seed =
        OperationId::try_from("019c0000-0000-7000-8000-000000000411".to_owned()).expect("op");
    let mut seed_req = create_request(identity.endpoint.clone(), op_seed.as_str(), root.path());
    seed_req.settings = Some(ProviderRequestedSettings {
        mode: Some("acceptEdits".to_owned()),
        ..Default::default()
    });
    sup_seed.create(seed_req).await.expect("admit seed create");
    let seeded = sup_seed
        .wait(ConversationOperationWaitRequest {
            operation_id: op_seed,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await
        .expect("seed create must succeed");
    let target = seeded.operation.target.expect("seeded session target");
    sup_seed.shutdown().await.expect("shutdown seed sup");

    // Restart supervisor: wire `session/load` SUCCEEDS, then Router's post-load activation
    // fails because `acceptEdits` is no longer advertised -> Hop 1 token & 0600 file MUST be revoked!
    let hub_load = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        crate::provider_test_support::registration_scope(store.clone()),
    ));
    let load_capture = root.path().join("load-activation.jsonl");
    let runtime_load = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch_with_behavior(&load_capture, false, "fail-restore-activation"),
        ProviderModelPicker::Standard,
        vec![stdio_server],
        hub_load.clone(),
        serde_json::to_value(&identity.endpoint)
            .and_then(serde_json::from_value)
            .expect("hub endpoint"),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("initialize load runtime");
    runtime_load.preparation_fixture.fault_restore();
    let tokens_load =
        Arc::new(SessionMcpTokenRegistry::with_stdio_token_dir(token_dir).expect("token registry"));
    let sup_load = ExternalProviderSupervisor::new_with_mcp_tokens(
        vec![runtime_load.into_binding(identity.clone())],
        store,
        Some(hub_load),
        None,
        clock,
        tokens_load.clone(),
    )
    .expect("load supervisor");
    let op_load =
        OperationId::try_from("019c0000-0000-7000-8000-000000000412".to_owned()).expect("op");
    let caller = caller_identity();
    sup_load
        .load(ConversationLoadRequest {
            operation_id: op_load.clone(),
            target,
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .expect("cwd"),
            requested_by: caller.clone(),
            approver: caller,
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
        })
        .await
        .expect("admit load");
    let load_err = sup_load
        .wait(ConversationOperationWaitRequest {
            operation_id: op_load,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await
        .expect_err("post-wire activation failure must fail load operation");
    assert!(
        load_capture.exists(),
        "wire session/load should succeed before activation fails: {load_err:?}"
    );
    let load_entry: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&load_capture)
            .expect("read load capture")
            .lines()
            .next()
            .expect("load line"),
    )
    .expect("json");
    let load_token = load_entry["token"]
        .as_str()
        .expect("captured restore token");
    let load_file = std::path::PathBuf::from(load_entry["tokenFile"].as_str().expect("file"));
    assert_eq!(
        tokens_load.authenticate(load_token),
        McpTokenAuthOutcome::Rejected,
        "post-wire restore activation failure must immediately revoke Hop 1 token"
    );
    assert!(
        !load_file.exists(),
        "post-wire restore activation failure must immediately unlink 0600 stdio token file"
    );
    sup_load.shutdown().await.expect("shutdown load sup");
}

#[tokio::test]
async fn retiring_initial_created_run_immediately_revokes_initial_hop1_token_without_close() {
    let root = tempfile::tempdir().expect("tempdir");
    let token_dir = root.path().join("mcp-tokens");
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("ops-initial-retire.sqlite"))
            .await
            .expect("store"),
    ));
    let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        crate::provider_test_support::registration_scope(store.clone()),
    ));
    let mut identity = binding_identity(
        "019c0000-0000-7000-8000-000000000501",
        "019c0000-0000-7000-8000-000000000502",
    );
    identity.capabilities = ProviderCapabilities::try_from(vec![
        ProviderCapability {
            name: ProviderCapabilityName::Create,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
        ProviderCapability {
            name: ProviderCapabilityName::Prompt,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        },
    ])
    .expect("capabilities");
    let stdio_server = McpHttpServer::new("router-session", "http://127.0.0.1:41971/mcp/session")
        .with_stdio_bridge(acp_client_runtime::McpStdioBridge {
            executable: "/usr/local/bin/codex-router".into(),
            arguments: vec!["mcp-stdio-bridge".to_owned()],
        });
    let capture = root.path().join("crash-initial.jsonl");
    let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch_with_behavior(&capture, false, "crash-on-prompt"),
        ProviderModelPicker::Standard,
        vec![stdio_server],
        hub.clone(),
        serde_json::to_value(&identity.endpoint)
            .and_then(serde_json::from_value)
            .expect("hub endpoint"),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("initialize runtime");
    let tokens =
        Arc::new(SessionMcpTokenRegistry::with_stdio_token_dir(token_dir).expect("token registry"));
    let sup = ExternalProviderSupervisor::new_with_mcp_tokens(
        vec![runtime.into_binding(identity.clone())],
        store,
        Some(hub),
        None,
        clock,
        tokens.clone(),
    )
    .expect("supervisor");
    sup.enable_unregistered_create_for_test();

    let op_create =
        OperationId::try_from("019c0000-0000-7000-8000-000000000511".to_owned()).expect("op");
    sup.create(create_request(
        identity.endpoint.clone(),
        op_create.as_str(),
        root.path(),
    ))
    .await
    .expect("admit create");
    let created = sup
        .wait(ConversationOperationWaitRequest {
            operation_id: op_create,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await
        .expect("create succeeds");
    let target = created.operation.target.expect("created target");

    let entry: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&capture)
            .expect("read capture")
            .lines()
            .next()
            .expect("line"),
    )
    .expect("json");
    let initial_token = entry["token"].as_str().expect("captured token");
    let initial_file = std::path::PathBuf::from(entry["tokenFile"].as_str().expect("file"));
    assert_eq!(
        tokens.authenticate(initial_token),
        McpTokenAuthOutcome::Authenticated(target.clone())
    );
    assert!(initial_file.exists());

    // Crash the ACP subprocess on prompt -> initial created generation retires WITHOUT close()!
    let op_prompt =
        OperationId::try_from("019c0000-0000-7000-8000-000000000512".to_owned()).expect("op");
    let caller = caller_identity();
    sup.prompt(collaboration_protocol::ConversationPromptRequest {
        operation_id: op_prompt.clone(),
        input_id: None,
        target,
        generation: None,
        requested_by: caller.clone(),
        approver: caller,
        prompt: collaboration_protocol::MessageContent::HumanUser {
            text: collaboration_protocol::MessageText::try_from("trigger crash".to_owned())
                .expect("text"),
        },
        delivery: Default::default(),
    })
    .await
    .expect("admit prompt");
    let _ = sup
        .wait(ConversationOperationWaitRequest {
            operation_id: op_prompt,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await;

    // BEFORE close() or shutdown(), retiring the initial created run MUST have revoked its token & unlinked its 0600 file!
    assert_eq!(
        tokens.authenticate(initial_token),
        McpTokenAuthOutcome::Rejected,
        "retiring initial created run must immediately revoke initial Hop 1 token"
    );
    assert!(
        !initial_file.exists(),
        "retiring initial created run must immediately unlink initial 0600 stdio token file"
    );
    sup.shutdown().await.expect("shutdown sup");
}
