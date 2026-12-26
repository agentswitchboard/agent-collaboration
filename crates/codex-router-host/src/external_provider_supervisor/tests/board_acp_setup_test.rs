async fn board_acp_fixture(
    clock: Arc<ManualClock>,
    steer_declined: bool,
) -> (SteeringSession, ManagedAcpNoticeAdapter, MailSessionRef) {
    use crate::provider_test_support::AcpFixtureScript;
    use collaboration_protocol::{
        ConversationBindingIdentity, ProviderKind, ProviderOperationKind,
    };
    use provider_session_machines::session_lifecycle_machine::RestoreVia;
    use serde_json::json;
    use switchboard_session_store_contracts::{ProviderOperationAdmission, ProviderSessionRecord};

    let root = tempfile::tempdir().unwrap();
    let receipt = root.path().join("wire.json");
    let mut identity = binding();
    identity.runtime.provider = ProviderKind::ClaudeCode;
    identity.endpoint.endpoint_id = collaboration_protocol::EndpointId::try_from(
        ProviderKind::ClaudeCode.canonical_endpoint_id().to_owned(),
    )
    .unwrap();
    let target = SessionRef {
        endpoint: identity.endpoint.clone(),
        session_id: SessionId::try_from("saved-board-notice-session".to_owned()).unwrap(),
    };
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let record = ProviderSessionRecord {
        account_profile_id: None,
        desired_state: Default::default(),
        antigravity_account_id: None,
        target: target.clone(),
        working_directory: ProviderWorkingDirectory::try_from(root.path().display().to_string())
            .unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: target.clone().into(),
        approver: target.clone().into(),
        updated_at_ms: 0,
        resume: Default::default(),
    };
    let operation =
        OperationId::try_from("019f0000-0000-7000-8000-0000000000aa".to_owned()).unwrap();
    store.record_session(&record).await.unwrap();
    store
        .admit(ProviderOperationAdmission {
            operation_id: operation.clone(),
            operation_kind: ProviderOperationKind::ConversationLoad,
            binding: ConversationBindingIdentity::ExternalProvider {
                binding: identity.clone(),
            },
            admitted_at_ms: 0,
        })
        .await
        .unwrap();
    store.record_target(&operation, &target, 0).await.unwrap();
    store.mark_may_have_dispatched(&operation, 0).await.unwrap();

    let script = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond(
            "init",
            json!({
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": true, "mcpCapabilities": {"http": true}},
                "agentInfo": {"name": "board-notice-acp-fixture", "version": "1"},
                "_meta": {"steering": {"supported": true}}
            }),
        )
        .expect_request(
            "load",
            "session/load",
            json!({"sessionId": "saved-board-notice-session"}),
        )
        .respond("load", json!({}))
        .record_diagnostics(receipt.clone())
        .expect_request(
            "first-board",
            "session/prompt",
            json!({
                "sessionId": "saved-board-notice-session",
                "prompt": [{"type": "text", "text": FIRST_BOARD_TEXT}]
            }),
        )
        .write_marker(&receipt.with_extension("prompt"));

    let script = if steer_declined {
        script
            .expect_request(
                "steer-board",
                "_session/steering",
                json!({
                    "sessionId": "saved-board-notice-session",
                    "prompt": [{"type": "text", "text": SECOND_BOARD_TEXT}]
                }),
            )
            .write_marker(&receipt.with_extension("steer"))
            .respond("steer-board", json!({"outcome": "promptRequired"}))
            .respond("first-board", json!({"stopReason": "end_turn"}))
            .expect_request(
                "retry-board",
                "session/prompt",
                json!({
                    "sessionId": "saved-board-notice-session",
                    "prompt": [{"type": "text", "text": SECOND_BOARD_TEXT}]
                }),
            )
            .write_marker(&receipt.with_extension("retry"))
            .respond("retry-board", json!({"stopReason": "end_turn"}))
    } else {
        script
            .expect_request(
                "steer-board",
                "_session/steering",
                json!({
                    "sessionId": "saved-board-notice-session",
                    "prompt": [{"type": "text", "text": SECOND_BOARD_TEXT}]
                }),
            )
            .write_marker(&receipt.with_extension("steer"))
            .respond("steer-board", json!({"outcome": "injected"}))
            .expect_message(json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": {"sessionId": "saved-board-notice-session"}
            }))
            .respond("first-board", json!({"stopReason": "cancelled"}))
    };

    let (supervisor, hub) = crate::provider_test_support::bind_scripted_provider(
        identity,
        script.launch(),
        Arc::new(Mutex::new(store)),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock,
    )
    .await
    .unwrap();
    let supervisor = Arc::new(supervisor);
    let owner = supervisor.session_owner_for(&target).unwrap();
    let restored = owner
        .restore_explicit(
            operation.as_str().parse().unwrap(),
            RestoreVia::Load,
            Box::new(record),
        )
        .await
        .unwrap();
    assert_eq!(
        supervisor.owner_session_activity(&target),
        crate::ProviderSessionActivity::Idle,
        "{:?}",
        restored.reply
    );
    let hub_target = serde_json::from_value(serde_json::to_value(&target).unwrap()).unwrap();
    let machine: MachineId = "019f0000-0000-7000-8000-000000000011".parse().unwrap();
    let recipient = MailSessionRef {
        machine_id: machine.clone(),
        session_id: String::from(target.session_id.clone()).parse().unwrap(),
    };
    let adapter = ManagedAcpNoticeAdapter::new(supervisor.clone(), machine);
    let rig = SteeringSession {
        _root: root,
        receipt,
        target,
        hub,
        hub_target,
        supervisor,
    };
    (rig, adapter, recipient)
}
