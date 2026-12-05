//! Verifies F4: partial-settings create (`CreatedWithoutSettings`) binds & adopts its
//! initial Hop 1 bearer token into `GenerationTokenCustody`, authenticating while live and
//! revoking + unlinking its `0600` file cleanly when that initial generation retires.

use std::sync::Arc;

use acp_client_runtime::{McpHttpServer, ProviderModelPicker};
use collaboration_contracts::{
    McpTokenAuthOutcome, ProviderConversationBackend, SessionMcpTokenAuthenticator,
};
use collaboration_protocol::{
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, ProviderCapabilities, ProviderCapability,
    ProviderCapabilityEvidence, ProviderCapabilityName, ProviderCapabilityStatus,
    ProviderRequestedSettings,
};
use collaboration_service::SessionMcpTokenRegistry;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

use super::{
    ExternalProviderRuntime, ExternalProviderSupervisor, binding_identity, caller_identity,
    create_request, peer_launch_with_behavior,
};

#[tokio::test]
async fn partial_settings_create_adopts_initial_hop1_lease_and_revokes_on_retire() {
    let root = tempfile::tempdir().expect("tempdir");
    let token_dir = root.path().join("mcp-tokens");
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("ops-partial-settings.sqlite"))
            .await
            .expect("store"),
    ));
    let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        store.clone(),
        clock.clone(),
    ));
    let mut identity = binding_identity(
        "019c0000-0000-7000-8000-000000000601",
        "019c0000-0000-7000-8000-000000000602",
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
    let capture = root.path().join("partial-settings.jsonl");
    let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch_with_behavior(&capture, false, "partial-settings-then-crash"),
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
        OperationId::try_from("019c0000-0000-7000-8000-000000000611".to_owned()).expect("op");
    let mut req = create_request(identity.endpoint.clone(), op_create.as_str(), root.path());
    req.settings = Some(ProviderRequestedSettings {
        mode: Some("acceptEdits".to_owned()),
        ..Default::default()
    });
    sup.create(req).await.expect("admit create");
    let waited = sup
        .wait(ConversationOperationWaitRequest {
            operation_id: op_create,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await
        .expect("partial-settings create succeeds as CreatedWithoutSettings");
    let ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::CreatedWithoutSettings { target, .. },
    } = waited.output
    else {
        panic!(
            "expected CreatedWithoutSettings settlement, got {:?}",
            waited.output
        );
    };

    let entry: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&capture)
            .expect("read capture")
            .lines()
            .next()
            .expect("line"),
    )
    .expect("json");
    let token = entry["token"].as_str().expect("captured token");
    let token_file = std::path::PathBuf::from(entry["tokenFile"].as_str().expect("file"));
    assert_eq!(
        tokens.authenticate(token),
        McpTokenAuthOutcome::Authenticated(target.clone()),
        "CreatedWithoutSettings live session MUST have its initial Hop 1 token bound"
    );
    assert!(
        token_file.exists(),
        "CreatedWithoutSettings live session MUST retain its 0600 stdio token file while live"
    );

    // Crash the ACP subprocess -> retiring the initial generation MUST revoke the adopted lease!
    let op_prompt =
        OperationId::try_from("019c0000-0000-7000-8000-000000000612".to_owned()).expect("op");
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

    assert_eq!(
        tokens.authenticate(token),
        McpTokenAuthOutcome::Rejected,
        "retiring CreatedWithoutSettings initial generation must revoke its Hop 1 token"
    );
    assert!(
        !token_file.exists(),
        "retiring CreatedWithoutSettings initial generation must unlink its 0600 stdio token file"
    );
    sup.shutdown().await.expect("shutdown sup");
}
