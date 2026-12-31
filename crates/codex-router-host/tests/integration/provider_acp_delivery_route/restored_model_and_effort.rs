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
use collaboration_protocol::{ConversationOperationFailureKind, ConversationResumeRequest};
use router_clock::ClockNow as _;
use serde_json::{Value, json};
use session_event_model::{SessionEvent, SessionItemKind};
use std::{sync::Arc, time::Duration};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{ProviderSessionRecord, ProviderSessionResumeInputs};
use tokio::net::UnixListener;

fn catalog(model: &str, effort: &str) -> Value {
    json!({"configOptions":[
        {"id":"model","name":"Model","category":"model","type":"select","currentValue":model,
         "options":[{"value":"default","name":"Default"},{"value":"saved","name":"Saved"},{"value":"other","name":"Other"}]},
        {"id":format!("{model}-effort"),"name":"Effort","category":"thought_level","type":"select",
         "currentValue":effort,"options":[{"value":"high","name":"High"},{"value":"low","name":"Low"}]}
    ]})
}

enum Answer {
    Report(Value),
    Reject(&'static str),
    Silent,
    Disconnect,
}

#[derive(Clone, Copy, PartialEq)]
enum Opening {
    Load,
    CursorLoad,
    Resume,
    SlowLoad,
}

fn initialize_agent(
    opening: Opening,
    capabilities: Value,
) -> (
    AcpFixtureScript,
    Arc<dyn acp_client_runtime::ProviderBehavior>,
) {
    let script =
        AcpFixtureScript::new().expect_request("init", "initialize", json!({"protocolVersion":1}));
    if opening == Opening::CursorLoad {
        let script = script
            .respond(
                "init",
                json!({
                    "protocolVersion":1,"agentCapabilities":capabilities,
                    "authMethods":[{"id":"cursor_login","name":"Cursor Login"}]
                }),
            )
            .expect_request("auth", "authenticate", json!({"methodId":"cursor_login"}))
            .respond("auth", json!({}))
            .expect_request("models", "cursor/list_available_models", json!({}))
            .respond("models", json!({"models":[]}));
        (script, Arc::new(acp_provider_adapters::CursorAcpBehavior))
    } else {
        let script = script.respond(
            "init",
            json!({"protocolVersion":1,"agentCapabilities":capabilities}),
        );
        (
            script,
            Arc::new(acp_provider_adapters::AntigravityAcpBehavior),
        )
    }
}

#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A failed setup or missing catalog invalidates the restore scenario."
)]
async fn check_restore(
    opening: Opening,
    saved: &str,
    saved_effort: &str,
    changes: &[(&str, &str, Answer)],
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
    let gate_path = root.path().join("gate.sock");
    let gate = UnixListener::bind(&gate_path).expect("fixture gate");
    let (method, capabilities) = match opening {
        Opening::Resume => (
            "session/resume",
            json!({"sessionCapabilities":{"resume":{}}}),
        ),
        Opening::Load | Opening::CursorLoad | Opening::SlowLoad => {
            ("session/load", json!({"loadSession":true}))
        }
    };
    let (script, behavior) = initialize_agent(opening, capabilities);
    let mut script = script.expect_request("open", method, session.clone());
    let silent = changes
        .iter()
        .any(|(_, _, reply)| matches!(reply, Answer::Silent));
    if silent {
        script = script.wait_for_socket_signal(&gate_path);
    }
    script = if opening == Opening::SlowLoad {
        // UW-25. The socket gate rejects any request during the wait, so
        // capture the retry before holding its answer until second 25.
        script
            .expect_request("retry", method, session.clone())
            .respond_error_saying("open", -32603, "Session was closed while loading")
            .wait_for_socket_signal(&gate_path)
            .respond("retry", catalog("default", "high"))
    } else {
        script.respond("open", catalog("default", "high"))
    };
    for (id, value, answer) in changes {
        script = script.expect_request(
            id,
            "session/set_config_option",
            json!({
                "sessionId":target.session_id,"configId":id,"value":value
            }),
        );
        if opening == Opening::SlowLoad || matches!(answer, Answer::Silent) {
            script = script.wait_for_socket_signal(&gate_path);
        }
        script = match answer {
            Answer::Report(catalog) => script.respond(id, catalog.clone()),
            Answer::Reject(reason) => script.respond_error_saying(id, -32000, reason),
            Answer::Silent => script,
            Answer::Disconnect => script.exit(),
        };
    }
    let script = script
        .expect_request("prompt", "session/prompt", session)
        .respond("prompt", json!({"stopReason":"end_turn"}));
    let (host, hub) = bind_scripted_provider(
        binding.clone(),
        script.launch(),
        Arc::new(tokio::sync::Mutex::new(store)),
        behavior,
        clock.clone(),
    )
    .await
    .expect("scripted provider");
    let wait = |operation_id| ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: PositiveSeconds::try_from(5).expect("wait budget"),
    };
    let load = OperationId::generate();
    if opening == Opening::Resume {
        host.resume(ConversationResumeRequest {
            operation_id: load.clone(),
            target: target.clone(),
            generation: Some(binding.generation.clone()),
            working_directory,
            requested_policy,
            requested_by: target.clone().into(),
            approver: target.clone().into(),
        })
        .await
        .expect("resume admitted");
    } else {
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
    }
    let mut held = None;
    let advances: &[u64] = if opening == Opening::SlowLoad {
        let start = clock.monotonic_now();
        let silence = Duration::from_secs(10);
        clock
            .not_due_check_now(start.after(Duration::from_secs(30)))
            .await;
        clock.not_due_check_now(start.after(silence)).await;
        clock.advance(silence).expect("trigger the silent retry");
        &[15, 6, 6]
    } else if silent {
        // Start the setting a second after the load so their deadlines cannot tie.
        &[1, 30]
    } else {
        &[]
    };
    for (stage, &seconds) in advances.iter().enumerate() {
        let arrived = tokio::select! {
            connected = gate.accept() => connected.expect("gated request").0,
            result = host.wait(wait(load.clone())) => panic!("restore ended before the next request {result:?}"),
        };
        // A retry shares the original deadline. Only a new setting starts
        // a fresh 30-second wait.
        if opening != Opening::SlowLoad || stage != 0 {
            clock
                .not_due_check_now(clock.monotonic_now().after(Duration::from_secs(30)))
                .await;
        }
        clock
            .advance(Duration::from_secs(seconds))
            .expect("advance one stage");
        if seconds == 30 {
            held = Some(arrived);
        }
    }
    let settlement = host.wait(wait(load)).await;
    if changes
        .iter()
        .any(|(_, _, reply)| matches!(reply, Answer::Disconnect))
    {
        let failure = settlement.expect_err("disconnect must retire the restore");
        assert_eq!(
            failure.kind,
            ConversationOperationFailureKind::OutcomeUnknown
        );
        assert!(String::from(failure.message).contains("disconnected"));
        host.shutdown().await.expect("shutdown");
        return;
    }
    let loaded = settlement.expect("restore settled");
    let ConversationOperationWaitOutput::Available { settlement } = loaded.output else {
        panic!("restore still pending");
    };
    match opening {
        Opening::CursorLoad => {
            let ConversationOperationSettlement::Loaded {
                effective_settings, ..
            } = settlement
            else {
                panic!("expected loaded session");
            };
            assert_eq!(effective_settings.model.as_deref(), Some(expected_model));
            assert_eq!(effective_settings.effort.as_deref(), Some(expected_effort));
        }
        Opening::Resume => assert!(matches!(
            settlement,
            ConversationOperationSettlement::Resumed { .. }
        )),
        _ => assert!(matches!(
            settlement,
            ConversationOperationSettlement::Loaded { .. }
        )),
    }
    drop(held);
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
    successful_restore(Opening::Load).await;
}

fn model_reply() -> (&'static str, &'static str, Answer) {
    ("model", "saved", Answer::Report(catalog("saved", "high")))
}

async fn successful_restore(opening: Opening) {
    check_restore(
        opening,
        "saved",
        "low",
        &[
            model_reply(),
            (
                "saved-effort",
                "low",
                Answer::Report(catalog("saved", "low")),
            ),
        ],
        "saved",
        "low",
        &[],
    )
    .await;
}

const SKIPPED: &str = r#"Saved effort "low" was not applied because model "saved" could not be restored. Continuing with effort "high"."#;
const UNCONFIRMED: &[&str] = &[
    r#"Saved model "saved" was not confirmed by the agent; last observed model was "default"."#,
    r#"Saved effort "low" was not applied because model "saved" could not be restored; last observed effort was "high"."#,
];

#[tokio::test]
async fn shared_settings_provider_skips_model_and_effort_restore_and_emits_notice() {
    check_restore(Opening::CursorLoad, "saved", "low", &[], "default", "high", &[
        r#"Saved model "saved" was not restored because this agent shares model across sessions. Continuing with model "default"."#,
        SKIPPED,
    ]).await;
}

#[tokio::test]
async fn shared_settings_provider_skips_effort_restore_when_model_already_matches() {
    check_restore(Opening::CursorLoad, "default", "low", &[], "default", "high", &[
        r#"Saved effort "low" was not restored because this agent shares effort across sessions. Continuing with effort "high"."#,
    ]).await;
}

#[tokio::test]
async fn missing_model_skips_effort_and_leaves_the_session_usable() {
    check_restore(Opening::Load,"removed", "low", &[], "default", "high", &[
        r#"Saved model "removed" is no longer offered by the agent. Continuing with model "default"."#,
        r#"Saved effort "low" was not applied because model "removed" could not be restored. Continuing with effort "high"."#,
    ]).await;
}

#[tokio::test]
async fn different_model_readback_replaces_the_catalog_and_skips_effort() {
    check_restore(Opening::Load,"saved","low",&[("model","saved",Answer::Report(catalog("other","high")))],"other","high",&[
        r#"Saved model "saved" was not applied (agent reported a different setting). Continuing with model "other"."#, SKIPPED,
    ]).await;
}

#[tokio::test]
async fn unreadable_model_reply_keeps_last_observation_and_skips_effort() {
    check_restore(
        Opening::Load,
        "saved",
        "low",
        &[("model", "saved", Answer::Report(json!({})))],
        "default",
        "high",
        UNCONFIRMED,
    )
    .await;
}

#[tokio::test]
async fn missing_effort_emits_notice_and_leaves_session_usable() {
    check_restore(Opening::Load,"saved", "removed-effort", &[model_reply()], "saved","high",&[
        r#"Saved effort "removed-effort" is no longer offered by the agent. Continuing with effort "high"."#,
    ]).await;
}

#[tokio::test]
async fn load_answered_and_silent_model_times_out_emits_notice_and_leaves_session_usable() {
    check_restore(
        Opening::Load,
        "saved",
        "low",
        &[("model", "saved", Answer::Silent)],
        "default",
        "high",
        UNCONFIRMED,
    )
    .await;
}

#[tokio::test]
async fn model_answered_and_silent_effort_times_out_emits_notice_and_leaves_session_usable() {
    check_restore(
        Opening::Load,
        "saved",
        "low",
        &[model_reply(), ("saved-effort", "low", Answer::Silent)],
        "saved",
        "high",
        &[r#"Saved effort "low" was not confirmed by the agent; last observed effort was "high"."#],
    )
    .await;
}

#[tokio::test]
async fn slow_load_plus_slow_model_and_effort_each_within_budget_succeeds() {
    successful_restore(Opening::SlowLoad).await;
}

#[tokio::test]
async fn agent_error_on_model_includes_error_reason_in_notice_and_leaves_session_usable() {
    check_restore(Opening::Load,"saved","low",&[("model","saved",Answer::Reject("model quota exceeded"))],"default","high",&[
        r#"Saved model "saved" was rejected by the agent (provider authentication is required (ACP code -32000)). Continuing with model "default"."#, SKIPPED,
    ]).await;
}

#[tokio::test]
async fn agent_error_on_effort_after_model_succeeded_emits_notice_and_leaves_session_usable() {
    check_restore(Opening::Load,"saved","low",&[model_reply(),("saved-effort","low",Answer::Reject("effort unsupported"))],"saved","high",&[
        r#"Saved effort "low" was rejected by the agent (provider authentication is required (ACP code -32000)). Continuing with effort "high"."#,
    ]).await;
}

#[tokio::test]
async fn disconnect_during_model_reapplication_fails_restore_as_disconnected() {
    check_restore(
        Opening::Load,
        "saved",
        "low",
        &[("model", "saved", Answer::Disconnect)],
        "default",
        "high",
        &[],
    )
    .await;
}

#[tokio::test]
async fn resume_restores_saved_model_and_effort() {
    successful_restore(Opening::Resume).await;
}
