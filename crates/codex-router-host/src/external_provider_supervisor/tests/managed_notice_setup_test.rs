async fn managed_notice_fixture(
    clock: Arc<ManualClock>,
    notices: NoticeScript,
    provider: collaboration_protocol::ProviderKind,
) -> SteeringSession {
    use crate::provider_test_support::AcpFixtureScript;
    use collaboration_protocol::{ConversationBindingIdentity, ProviderOperationKind};
    use provider_session_machines::session_lifecycle_machine::RestoreVia;
    use serde_json::json;
    use switchboard_session_store_contracts::{ProviderOperationAdmission, ProviderSessionRecord};

    let root = tempfile::tempdir().unwrap();
    let receipt = root.path().join("wire.json");
    let mut identity = binding();
    identity.runtime.provider = provider;
    let endpoint_name = provider.canonical_endpoint_id();
    identity.endpoint.endpoint_id =
        collaboration_protocol::EndpointId::try_from(endpoint_name.to_owned()).unwrap();
    let target = SessionRef {
        endpoint: identity.endpoint.clone(),
        session_id: SessionId::try_from("saved-notice-session".to_owned()).unwrap(),
    };
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let record = ProviderSessionRecord {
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
    let operation = OperationId::generate();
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
    let script =
        AcpFixtureScript::new().expect_request("init", "initialize", json!({"protocolVersion": 1}));
    let script = if matches!(notices, NoticeScript::DirectWithLoggedOutReport) {
        script.send(json!({
            "jsonrpc": "2.0",
            "method": "_auth/status_update",
            "params": {"authStatus": {"kind": "none", "label": "Signed out"}}
        }))
    } else {
        script
    };
    let setting_catalogue = |value: &str| {
        json!({"configOptions": [{
            "id": "model", "name": "Model", "category": "model", "type": "select",
            "currentValue": value,
            "options": [{"value":"old","name":"Old"},{"value":"new","name":"New"}]
        }]})
    };
    let loaded = if matches!(notices, NoticeScript::SettingWork) {
        setting_catalogue("old")
    } else {
        json!({})
    };
    let steering = matches!(
        notices,
        NoticeScript::DirectThenSteer
            | NoticeScript::HumanThenNoticeSteer
            | NoticeScript::HumanWithQueuedPrompt
            | NoticeScript::DirectThenProviderDeclinesSteer
            | NoticeScript::DirectThenProviderStartsTurn
            | NoticeScript::DirectWithSteeringAvailable
    );
    let steering = steering
        || (matches!(notices, NoticeScript::WakeModes)
            && provider == collaboration_protocol::ProviderKind::ClaudeCode);
    #[cfg(debug_assertions)]
    let steering = steering || matches!(notices, NoticeScript::OrdinarySteer(_));
    let script = script
        .respond(
            "init",
            json!({
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": true, "mcpCapabilities": {"http": true}},
                "agentInfo": {"name": "managed-notice-fixture", "version": "1"},
                "_meta": {"steering": {"supported": steering}}
            }),
        )
        .expect_request(
            "load",
            "session/load",
            json!({"sessionId": "saved-notice-session"}),
        )
        .respond("load", loaded)
        .record_diagnostics(receipt.clone());
    #[cfg(debug_assertions)]
    let (script, notices) = match notices {
        NoticeScript::OrdinarySteer(action) => (
            steer_work_receipt::steer_script(script, &receipt, action),
            NoticeScript::NoWrite,
        ),
        _ => (script, notices),
    };
    let script = if matches!(notices, NoticeScript::WakeModes) {
        wake_delivery::script(script, provider, &receipt)
    } else if matches!(notices, NoticeScript::SettingWork) {
        script
            .expect_terminal_request(
                "setter",
                "session/set_config_option",
                json!({"sessionId": "saved-notice-session", "configId":"model", "value":"new"}),
            )
            .write_marker(&receipt.with_extension("setting"))
            .respond("setter", setting_catalogue("new"))
    } else if !matches!(notices, NoticeScript::NoWrite) {
        let foreground = match notices {
            NoticeScript::DirectThenProviderStartsTurn => "Hold the foreground turn",
            NoticeScript::HumanThenNoticeSteer
            | NoticeScript::HumanEndBeforeDirectNotice
            | NoticeScript::HumanWithQueuedPrompt => HUMAN_TEXT,
            _ => NOTICE_TEXT,
        };
        let script = script
            .expect_request(
                "notice",
                "session/prompt",
                json!({
                    "sessionId": "saved-notice-session",
                    "prompt": [{"type": "text", "text": foreground}]
                }),
            )
            .write_marker(&receipt.with_extension("prompt"));
        if matches!(notices, NoticeScript::HumanEndBeforeDirectNotice) {
            script
                .wait_for_socket_signal(&receipt.with_extension("end.sock"))
                .respond("notice", json!({"stopReason": "end_turn"}))
                .expect_terminal_request(
                    "late-notice",
                    "session/prompt",
                    json!({
                        "sessionId": "saved-notice-session",
                        "prompt": [{"type": "text", "text": NOTICE_TEXT}]
                    }),
                )
                .write_marker(&receipt.with_extension("late-notice"))
                .respond("late-notice", json!({"stopReason": "end_turn"}))
        } else if matches!(notices, NoticeScript::DirectThenProviderDeclinesSteer) {
            script
                .expect_request(
                    "steer",
                    "_session/steering",
                    json!({"sessionId": "saved-notice-session"}),
                )
                .write_marker(&receipt.with_extension("steer"))
                .respond("steer", json!({"outcome":"promptRequired"}))
                .respond("notice", json!({"stopReason": "end_turn"}))
                // A fallback build also completes this request. The test checks
                // its marker before advancing the clock and offering the retry.
                .expect_request(
                    "retry",
                    "session/prompt",
                    json!({
                        "sessionId": "saved-notice-session",
                        "prompt": [{"type": "text", "text": NOTICE_TEXT}]
                    }),
                )
                .write_marker(&receipt.with_extension("retry"))
                .respond("retry", json!({"stopReason": "end_turn"}))
        } else if matches!(notices, NoticeScript::DirectThenProviderStartsTurn) {
            script
                .expect_recorded_request(
                    "steer",
                    "_session/steering",
                    json!({
                        "sessionId": "saved-notice-session",
                        "prompt": [{"type": "text", "text": NOTICE_TEXT}]
                    }),
                    &receipt.with_extension("traffic"),
                )
                .respond("notice", json!({"stopReason": "end_turn"}))
                .wait_for_socket_signal(&receipt.with_extension("sock"))
                .respond("steer", json!({"outcome": "startedNewTurn"}))
        } else {
            let script = if matches!(
                notices,
                NoticeScript::DirectThenSteer
                    | NoticeScript::HumanThenNoticeSteer
                    | NoticeScript::HumanWithQueuedPrompt
            ) {
                script
                    .expect_request(
                        "steer",
                        "_session/steering",
                        json!({
                            "sessionId": "saved-notice-session",
                            "prompt": [{"type": "text", "text": NOTICE_TEXT}]
                        }),
                    )
                    .write_marker(&receipt.with_extension("steer"))
                    .respond("steer", json!({"outcome": "injected"}))
            } else {
                script
            };
            let script = script.expect_message(json!({
                "jsonrpc": "2.0", "method": "session/cancel",
                "params": {"sessionId": "saved-notice-session"}
            }));
            let script = if matches!(notices, NoticeScript::HoldCancelTerminal) {
                script.wait_for_socket_signal(&receipt.with_extension("cancel.sock"))
            } else {
                script
            };
            let script = script.respond("notice", json!({"stopReason": "cancelled"}));
            if matches!(notices, NoticeScript::HumanWithQueuedPrompt) {
                admission::expect_queued_prompt(script, &receipt)
            } else {
                script
            }
        }
    } else {
        script
    };
    let (supervisor, hub) = crate::provider_test_support::bind_scripted_provider(
        identity,
        script.launch(),
        Arc::new(Mutex::new(store)),
        if matches!(notices, NoticeScript::WakeModes)
            && provider == collaboration_protocol::ProviderKind::Antigravity
        {
            Arc::new(acp_provider_adapters::AntigravityAcpBehavior)
        } else {
            Arc::new(acp_provider_adapters::StandardAcpBehavior)
        },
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
        "{:?}; wire receipt {:?}",
        restored.reply,
        std::fs::read_to_string(&receipt)
    );
    let hub_target = serde_json::from_value(serde_json::to_value(&target).unwrap()).unwrap();
    SteeringSession {
        _root: root,
        receipt,
        target,
        hub,
        hub_target,
        supervisor,
    }
}
