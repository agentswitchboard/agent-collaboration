//! Verifies F4: partial-settings create (`CreatedWithoutSettings`) binds & adopts its
//! initial Hop 1 bearer token into `GenerationTokenCustody`, authenticating while live and
//! revoking cleanly when that initial generation retires.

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
        clock.clone(),
        crate::provider_test_support::registration_scope(store.clone()),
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
    let http_server = McpHttpServer::new("router-session", "http://127.0.0.1:41971/mcp/session")
        .with_stdio_bridge(acp_client_runtime::McpStdioBridge {
            executable: "/usr/local/bin/codex-router".into(),
            arguments: vec!["mcp-stdio-bridge".to_owned()],
        });
    let capture = root.path().join("partial-settings.jsonl");
    let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch_with_behavior(&capture, true, "partial-settings-then-crash"),
        ProviderModelPicker::Standard,
        vec![http_server],
        hub.clone(),
        serde_json::to_value(&identity.endpoint)
            .and_then(serde_json::from_value)
            .expect("hub endpoint"),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("initialize runtime");
    let tokens = Arc::new(
        SessionMcpTokenRegistry::with_stdio_token_dir(token_dir.clone()).expect("token registry"),
    );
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
    assert_eq!(
        tokens.authenticate(token),
        McpTokenAuthOutcome::Authenticated(target.clone()),
        "CreatedWithoutSettings live session MUST have its initial Hop 1 token bound"
    );
    assert_eq!(std::fs::read_dir(&token_dir).unwrap().count(), 0);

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
    assert_eq!(std::fs::read_dir(&token_dir).unwrap().count(), 0);
    sup.shutdown().await.expect("shutdown sup");
}

#[tokio::test]
async fn late_close_waiter_after_successor_restore_preserves_gen2_hop1_token() {
    use provider_session_machines::session_lifecycle_machine::SessionLifecycle;

    let root = tempfile::tempdir().expect("tempdir");
    let token_dir = root.path().join("mcp-tokens");
    let capture = root.path().join("close-restore-race.jsonl");
    let (sup, tokens, identity) = reset_supervisor(root.path(), &capture).await;
    // 1. Create generation 1 and capture its Hop 1 token.
    let op_create =
        OperationId::try_from("019c0000-0000-7000-8000-000000000711".to_owned()).expect("op");
    sup.create(create_request(
        identity.endpoint.clone(),
        op_create.as_str(),
        root.path(),
    ))
    .await
    .expect("admit create");
    let target = super::wait_created_session(&sup, op_create).await;
    let gen1_entry: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&capture)
            .expect("read capture")
            .lines()
            .next()
            .expect("gen1 line"),
    )
    .expect("gen1 json");
    let gen1_token = gen1_entry["token"].as_str().expect("gen1 token");
    assert_eq!(
        tokens.authenticate(gen1_token),
        McpTokenAuthOutcome::Authenticated(target.clone())
    );
    assert_eq!(std::fs::read_dir(&token_dir).unwrap().count(), 0);

    let op_prompt =
        OperationId::try_from("019c0000-0000-7000-8000-000000000714".to_owned()).expect("op");
    let caller = caller_identity();
    sup.prompt(collaboration_protocol::ConversationPromptRequest {
        operation_id: op_prompt.clone(),
        input_id: None,
        target: target.clone(),
        generation: None,
        requested_by: caller.clone(),
        approver: caller,
        prompt: collaboration_protocol::MessageContent::HumanUser {
            text: collaboration_protocol::MessageText::try_from("reset conversation".to_owned())
                .expect("text"),
        },
        delivery: Default::default(),
    })
    .await
    .expect("admit prompt");
    let reset = sup
        .wait(ConversationOperationWaitRequest {
            operation_id: op_prompt,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await
        .unwrap();
    assert!(matches!(
        reset.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::PromptCompleted { .. }
        }
    ));
    assert_eq!(
        tokens.authenticate(gen1_token),
        McpTokenAuthOutcome::Authenticated(target.clone())
    );
    // 2. Start generation 1's close waiter and hold it paused right after RetireRoute transitions
    //    the owner to NotLoaded, BEFORE the close waiter resumes to process CloseFinished.
    let owner = sup.session_owner_for(&target).expect("session owner");
    let mut snapshots = owner.snapshots();
    let op_close =
        OperationId::try_from("019c0000-0000-7000-8000-000000000712".to_owned()).expect("op");
    let mut close_fut = Box::pin(super::super::provider_owner_operations::close(
        &sup,
        op_close,
        target.clone(),
        true,
    ));
    tokio::select! {
        biased;
        changed = snapshots.wait_for(|snapshot| matches!(snapshot.lifecycle, SessionLifecycle::NotLoaded { .. })) => {
            changed.expect("owner transitioned to NotLoaded");
        }
        _ = &mut close_fut => {
            panic!("close waiter unexpectedly finished before NotLoaded pause");
        }
    }

    // RetireRoute must have ALREADY revoked generation 1's exact lease.
    assert_eq!(
        tokens.authenticate(gen1_token),
        McpTokenAuthOutcome::Rejected,
        "RetireRoute must revoke generation 1 token immediately when transitioning to NotLoaded"
    );
    assert_eq!(std::fs::read_dir(&token_dir).unwrap().count(), 0);

    // 3. While the old generation 1 close waiter is still paused, immediately restore generation 2!
    let op_load =
        OperationId::try_from("019c0000-0000-7000-8000-000000000713".to_owned()).expect("op");
    let caller = caller_identity();
    sup.load(collaboration_protocol::ConversationLoadRequest {
        operation_id: op_load.clone(),
        target: target.clone(),
        generation: None,
        working_directory: collaboration_protocol::ProviderWorkingDirectory::try_from(
            root.path().display().to_string(),
        )
        .expect("cwd"),
        requested_by: caller.clone(),
        approver: caller,
        requested_policy: collaboration_protocol::ProviderRequestedPolicy {
            access: collaboration_protocol::RouterAccess::WriteRestricted,
        },
    })
    .await
    .expect("admit restore load");
    let load_waited = sup
        .wait(ConversationOperationWaitRequest {
            operation_id: op_load,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await
        .expect("wait restore load");
    assert!(
        matches!(
            load_waited.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Loaded { .. }
            }
        ),
        "expected Loaded settlement for generation 2 restore, got {:?}",
        load_waited.output
    );

    let capture_raw = std::fs::read_to_string(&capture).expect("read capture after restore");
    let lines: Vec<&str> = capture_raw.lines().collect();
    assert_eq!(lines.len(), 2, "expected session/new + session/load");
    let gen2_entry: serde_json::Value = serde_json::from_str(lines[1]).expect("gen2 json");
    assert_eq!(gen2_entry["method"], "session/load");
    assert_eq!(gen2_entry["sessionId"], "inner-two");
    let gen2_token = gen2_entry["token"].as_str().expect("gen2 token");
    assert_ne!(gen1_token, gen2_token);
    assert_eq!(
        tokens.authenticate(gen2_token),
        McpTokenAuthOutcome::Authenticated(target.clone())
    );
    assert_eq!(std::fs::read_dir(&token_dir).unwrap().count(), 0);

    // 4. Now resume the held generation 1 close waiter to completion.
    //    Because close no longer runs a session-wide revoke, generation 2's Hop 1 token MUST survive!
    let close_completion = close_fut.await;
    match close_completion {
        super::super::ProviderOperationCompletion::Owned {
            result: Ok(ConversationOperationSettlement::Closed { .. }),
            ..
        } => {}
        _ => panic!("expected Closed completion from held close waiter"),
    }
    assert_eq!(
        tokens.authenticate(gen2_token),
        McpTokenAuthOutcome::Authenticated(target.clone()),
        "late generation 1 close waiter MUST NOT revoke generation 2's restored Hop 1 token"
    );
    assert_eq!(std::fs::read_dir(&token_dir).unwrap().count(), 0);

    sup.shutdown().await.expect("shutdown sup");
    assert_eq!(
        tokens.authenticate(gen2_token),
        McpTokenAuthOutcome::Rejected
    );
    assert!(
        !token_dir.try_exists().unwrap() || std::fs::read_dir(&token_dir).unwrap().next().is_none()
    );
    drop(sup);
    // A new supervisor has no in-memory provider ID and must read the same reset from SQLite.
    let capture = root.path().join("restart.jsonl");
    let (sup, tokens, _) = reset_supervisor(root.path(), &capture).await;
    let op_load =
        OperationId::try_from("019c0000-0000-7000-8000-000000000715".to_owned()).expect("op");
    let caller = caller_identity();
    sup.load(collaboration_protocol::ConversationLoadRequest {
        operation_id: op_load.clone(),
        target: target.clone(),
        generation: None,
        working_directory: collaboration_protocol::ProviderWorkingDirectory::try_from(
            root.path().display().to_string(),
        )
        .expect("cwd"),
        requested_by: caller.clone(),
        approver: caller,
        requested_policy: collaboration_protocol::ProviderRequestedPolicy {
            access: collaboration_protocol::RouterAccess::WriteRestricted,
        },
    })
    .await
    .expect("admit restore load");
    let load_waited = sup
        .wait(ConversationOperationWaitRequest {
            operation_id: op_load,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await
        .expect("wait restore load");
    assert!(
        matches!(
            load_waited.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Loaded { .. }
            }
        ),
        "expected Loaded settlement for generation 2 restore, got {:?}",
        load_waited.output
    );

    let restored: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&capture)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(restored["sessionId"], "inner-two");
    assert_eq!(
        tokens.authenticate(restored["token"].as_str().unwrap()),
        McpTokenAuthOutcome::Authenticated(target)
    );
    sup.shutdown().await.unwrap();
}

async fn reset_supervisor(
    root: &std::path::Path,
    capture: &std::path::Path,
) -> (
    ExternalProviderSupervisor,
    Arc<SessionMcpTokenRegistry>,
    collaboration_protocol::ProviderBindingIdentity,
) {
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.join("ops-close-restore-race.sqlite"))
            .await
            .expect("store"),
    ));
    let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        crate::provider_test_support::registration_scope(store.clone()),
    ));
    let mut identity = binding_identity(
        "019c0000-0000-7000-8000-000000000701",
        "019c0000-0000-7000-8000-000000000702",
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
    let http_server = McpHttpServer::new("router-session", "http://127.0.0.1:41971/mcp/session")
        .with_stdio_bridge(acp_client_runtime::McpStdioBridge {
            executable: "/usr/local/bin/codex-router".into(),
            arguments: vec!["mcp-stdio-bridge".to_owned()],
        });

    let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch_with_behavior(capture, true, "restore-after-close"),
        ProviderModelPicker::Standard,
        vec![http_server],
        hub.clone(),
        serde_json::to_value(&identity.endpoint)
            .and_then(serde_json::from_value)
            .expect("hub endpoint"),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("initialize runtime");
    let tokens = Arc::new(
        SessionMcpTokenRegistry::with_stdio_token_dir(root.join("mcp-tokens"))
            .expect("token registry"),
    );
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

    (sup, tokens, identity)
}
