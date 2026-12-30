//! The saved choices come from the store and the reported choices from ACP.
use super::{provider_binding, target};
use codex_router_host::provider_test_support::{AcpFixtureScript, bind_scripted_provider};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationLoadRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, ConversationPromptRequest, MessageContent, MessageDelivery,
    MessageText, OperationId, PositiveSeconds, ProviderConfigValueView, ProviderRequestedPolicy,
    ProviderSessionInspectRequest, ProviderWorkingDirectory, RouterAccess,
};
use serde_json::{Value, json};
use session_event_model::{SessionEvent, SessionItemKind};
use std::sync::Arc;
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{ProviderSessionRecord, ProviderSessionResumeInputs};

fn catalog(model: &str, effort: &str) -> Value {
    json!({"configOptions":[
        {"id":"model","name":"Model","category":"model","type":"select","currentValue":model,
         "options":[{"value":"default","name":"Default"},{"value":"saved","name":"Saved"},{"value":"other","name":"Other"}]},
        {"id":format!("{model}-effort"),"name":"Effort","category":"thought_level","type":"select",
         "currentValue":effort,"options":[{"value":"high","name":"High"},{"value":"low","name":"Low"}]}
    ]})
}

#[expect(
    clippy::expect_used,
    reason = "A failed setup or missing catalog invalidates the restore scenario."
)]
async fn check_restore(
    saved: &str,
    saved_effort: &str,
    changes: &[(&str, &str, Value)],
    expected_model: &str,
    expected_effort: &str,
    expected_notices: &[&str],
) {
    let root = tempfile::tempdir().expect("restore root");
    let clock = crate::provider_test_clock();
    // Use the fixture's single-door identity. The adapter is real, but this
    // scripted peer has no account pool to pin an enrolled session to.
    let target = target();
    let binding = provider_binding(&target);
    let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("store");
    let working_directory =
        ProviderWorkingDirectory::try_from(root.path().display().to_string()).expect("cwd");
    let requested_policy = ProviderRequestedPolicy {
        access: RouterAccess::WriteRestricted,
    };
    store
        .record_session(&ProviderSessionRecord {
            desired_state: Default::default(),
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: working_directory.clone(),
            requested_policy: requested_policy.clone(),
            created_by: target.clone().into(),
            approver: target.clone().into(),
            updated_at_ms: 1,
            resume: ProviderSessionResumeInputs {
                requested_model: Some(saved.into()),
                requested_effort: Some(saved_effort.into()),
                ..Default::default()
            },
        })
        .await
        .expect("seed session");
    let session = json!({"sessionId":target.session_id});
    let mut script = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion":1}))
        .respond(
            "init",
            json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true}}),
        )
        .expect_request("load", "session/load", session.clone())
        .respond("load", catalog("default", "high"));
    for (id, value, answer) in changes {
        script = script
            .expect_request(
                id,
                "session/set_config_option",
                json!({
                    "sessionId":target.session_id,"configId":id,"value":value
                }),
            )
            .respond(id, answer.clone());
    }
    let script = script
        .expect_request("prompt", "session/prompt", session)
        .respond("prompt", json!({"stopReason":"end_turn"}));
    let (host, hub) = bind_scripted_provider(
        binding.clone(),
        script.launch(),
        Arc::new(tokio::sync::Mutex::new(store)),
        Arc::new(acp_provider_adapters::AntigravityAcpBehavior),
        clock,
    )
    .await
    .expect("scripted provider");
    let wait = |operation_id| ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: PositiveSeconds::try_from(5).expect("wait budget"),
    };
    let load = OperationId::generate();
    host.load(ConversationLoadRequest {
        operation_id: load.clone(),
        target: target.clone(),
        generation: Some(binding.generation.clone()),
        working_directory,
        requested_policy,
        requested_by: target.clone().into(),
        approver: target.clone().into(),
    })
    .await
    .expect("load admitted");
    let loaded = host.wait(wait(load)).await.expect("load settled");
    assert!(
        matches!(
            loaded.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Loaded { .. }
            }
        ),
        "{loaded:?}"
    );
    let inspected = host
        .inspect_session(ProviderSessionInspectRequest {
            target: target.clone(),
        })
        .await
        .expect("inspect");
    let options = inspected
        .settings_catalog
        .expect("reported catalog")
        .config_options;
    for (id, expected) in [
        ("model".to_owned(), expected_model),
        (format!("{expected_model}-effort"), expected_effort),
    ] {
        let option = options
            .iter()
            .find(|option| option.id == id)
            .expect("reported option");
        assert_eq!(
            option.current_value,
            ProviderConfigValueView::Select {
                value: expected.into()
            }
        );
    }
    let board =
        collaboration_protocol::ProviderIdentity::session_to_board(&target).expect("hub target");
    let mut live = hub.attach_loaded_live(&board).await.expect("live session");
    let prompt = OperationId::generate();
    host.prompt(ConversationPromptRequest {
        delivery: MessageDelivery::Auto,
        input_id: None,
        operation_id: prompt.clone(),
        target: target.clone(),
        generation: Some(binding.generation),
        requested_by: target.clone().into(),
        approver: target.into(),
        prompt: MessageContent::HumanUser {
            text: MessageText::try_from("still usable".to_owned()).expect("prompt"),
        },
    })
    .await
    .expect("prompt admitted");
    let result = host.wait(wait(prompt)).await.expect("prompt settled");
    assert!(
        matches!(
            result.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::PromptCompleted { .. }
            }
        ),
        "{result:?}"
    );
    // The completed prompt fences the reader's earlier activation messages.
    let mut notices = Vec::new();
    let mut history = live.snapshot.into_iter();
    loop {
        let fact = match history.next() {
            Some(event) => event,
            None => live
                .receiver
                .recv()
                .await
                .expect("prompt end on live stream"),
        };
        match fact.event {
            SessionEvent::ItemStarted { item } if item.kind == SessionItemKind::Notice => {
                notices.push(item.text.expect("visible notice"));
            }
            SessionEvent::TurnEnded { .. } => break,
            _ => {}
        }
    }
    assert_eq!(notices, expected_notices);
    host.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn load_restores_model_then_effort_from_the_new_catalog() {
    check_restore(
        "saved",
        "low",
        &[
            ("model", "saved", catalog("saved", "high")),
            ("saved-effort", "low", catalog("saved", "low")),
        ],
        "saved",
        "low",
        &[],
    )
    .await;
}

#[tokio::test]
async fn missing_model_skips_effort_and_leaves_the_session_usable() {
    check_restore("removed", "low", &[], "default", "high", &[
        r#"Saved model "removed" is no longer offered by the agent. Continuing with model "default"."#,
        r#"Saved effort "low" was not applied because model "removed" could not be restored. Continuing with effort "high"."#,
    ]).await;
}

#[tokio::test]
async fn different_model_readback_replaces_the_catalog_and_skips_effort() {
    check_restore(
        "saved",
        "low",
        &[("model", "saved", catalog("other", "high"))],
        "other",
        "high",
        &[
            r#"Saved model "saved" was rejected by the agent. Continuing with model "other"."#,
            r#"Saved effort "low" was not applied because model "saved" could not be restored. Continuing with effort "high"."#,
        ],
    )
    .await;
}

#[tokio::test]
async fn unreadable_model_reply_keeps_last_observation_and_skips_effort() {
    check_restore("saved", "low", &[("model", "saved", json!({}))], "default", "high", &[
        r#"Saved model "saved" was not confirmed by the agent. Continuing with model "default"."#,
        r#"Saved effort "low" was not applied because model "saved" could not be restored. Continuing with effort "high"."#,
    ]).await;
}

#[tokio::test]
async fn missing_effort_emits_notice_and_leaves_session_usable() {
    check_restore("saved", "removed-effort", &[("model","saved",catalog("saved","high"))], "saved","high",&[
        r#"Saved effort "removed-effort" is no longer offered by the agent. Continuing with effort "high"."#,
    ]).await;
}
