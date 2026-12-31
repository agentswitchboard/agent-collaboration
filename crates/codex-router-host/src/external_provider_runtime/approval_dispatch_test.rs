use super::*;
use acp_scripted_fixture::AcpFixtureScript;
use serde_json::{Value, json};

fn interaction_script(
    method: &str,
    params: Value,
    refusal: Value,
    duplicate_in_flight: bool,
) -> AcpFixtureScript {
    let callback = json!({"jsonrpc":"2.0","id":"callback","method":method,"params":params});
    let reply = json!({"jsonrpc":"2.0","id":"callback","result":refusal});
    let (callbacks, reply) = if duplicate_in_flight {
        (json!([callback.clone(), callback]), json!([reply]))
    } else {
        (callback, reply)
    };
    ready_script_for(method == "cursor/ask_question")
        .expect_request("first", "session/prompt", json!({"sessionId":"session-a"}))
        .send(json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":"session-a","update":{
                "sessionUpdate":"tool_call","toolCallId":"interaction-tool","title":"Interaction",
                "kind":"other","status":"pending"
            }
        }}))
        .send(callbacks)
        .expect_message(reply)
        .expect_message(
            json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"session-a"}}),
        )
        .respond("first", json!({"stopReason":"cancelled"}))
        .expect_request("next", "session/prompt", json!({"sessionId":"session-a"}))
        .send(json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":"session-a","update":{
                "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"next reply"}
            }
        }}))
        .respond("next", json!({"stopReason":"end_turn"}))
}

fn ready_script() -> AcpFixtureScript {
    ready_script_for(false)
}

fn ready_script_for(cursor: bool) -> AcpFixtureScript {
    let init = AcpFixtureScript::new().expect_request(
        "initialize",
        "initialize",
        json!({"protocolVersion":1}),
    );
    let script = if cursor {
        init.respond("initialize",json!({"protocolVersion":1,"agentCapabilities":{},"authMethods":[{"id":"cursor_login","name":"Cursor login"}]}))
            .expect_request("login","authenticate",json!({"methodId":"cursor_login"}))
            .respond("login",json!({}))
            .expect_request("models","cursor/list_available_models",json!({}))
            .respond("models",json!({"models":[]}))
    } else {
        init.respond(
            "initialize",
            json!({"protocolVersion":1,"agentCapabilities":{},
            "agentInfo":{"name":"managed-refusal-fixture","version":"1"}}),
        )
    };
    script
        .expect_request("create", "session/new", json!({}))
        .respond("create", json!({"sessionId":"session-a"}))
}

async fn start_scripted_provider(script: AcpFixtureScript) -> ExternalProviderRuntime {
    start_provider_for(script, false).await
}

async fn start_provider_for(script: AcpFixtureScript, cursor: bool) -> ExternalProviderRuntime {
    let runtime = ExternalProviderRuntime::initialize(
        script.launch(),
        if cursor {
            Arc::new(acp_provider_adapters::CursorAcpBehavior)
        } else {
            Arc::new(acp_provider_adapters::StandardAcpBehavior)
        },
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .expect("managed provider initialization");
    runtime
        .create_session(PathBuf::from("/tmp"))
        .await
        .expect("session creation");
    runtime
}

async fn exercise_managed_acp_callbacks(duplicate_in_flight: bool) {
    for (method, params, refusal) in [
        (
            "session/request_permission",
            json!({"sessionId":"session-a","toolCall":{"toolCallId":"interaction-tool","title":"Run"},
                "options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"}]}),
            json!({"outcome":{"outcome":"cancelled"}}),
        ),
        (
            "cursor/ask_question",
            json!({"toolCallId":"interaction-tool","title":"Choose","questions":[
                {"id":"choice","prompt":"Proceed?","options":[{"id":"yes","label":"Yes"}]}
            ]}),
            json!({"outcome":{"outcome":"cancelled"}}),
        ),
        (
            "elicitation/create",
            json!({"mode":"form","sessionId":"session-a","message":"Confirm",
                "requestedSchema":{"type":"object","properties":{"answer":{"type":"string"}}}}),
            json!({"action":"cancel"}),
        ),
    ] {
        let runtime = start_provider_for(
            interaction_script(method, params, refusal, duplicate_in_flight),
            method == "cursor/ask_question",
        )
        .await;
        let first = runtime
            .prompt("session-a".into(), "request".into())
            .await
            .expect("provider terminal after callback refusal");
        assert_eq!(
            first.stop_reason,
            ProviderPromptStopReason::Cancelled,
            "{method}"
        );
        if method == "session/request_permission" {
            assert_eq!(
                first
                    .permission_refusal_reason
                    .as_ref()
                    .map(ExternalProviderApprovalRefusalReason::code),
                Some("sessionWithoutApprovals"),
            );
        }
        let next = runtime
            .prompt("session-a".into(), "next".into())
            .await
            .expect("next prompt on the same session");
        assert_eq!(next.stop_reason, ProviderPromptStopReason::EndTurn);
        assert_eq!(next.output, "next reply");
        runtime.shutdown().await;
    }
}

#[tokio::test]
async fn managed_acp_callbacks_refuse_before_cancel_and_next_prompt_succeeds() {
    exercise_managed_acp_callbacks(false).await;
}

#[tokio::test]
async fn managed_acp_in_flight_duplicate_replies_and_cancels_once() {
    exercise_managed_acp_callbacks(true).await;
}

#[tokio::test]
async fn managed_permission_after_explicit_cancel_replies_without_a_second_cancel() {
    let root = tempfile::tempdir().expect("ACP fixture directory");
    let prompt_received = root.path().join("prompt-received");
    let script = ready_script()
        .expect_request("first", "session/prompt", json!({"sessionId":"session-a"}))
        .write_marker(&prompt_received)
        .expect_message(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"session-a"}}))
        .send(json!({"jsonrpc":"2.0","id":"late","method":"session/request_permission","params":{
            "sessionId":"session-a","toolCall":{"toolCallId":"late-tool","title":"Late permission"},
            "options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"}]
        }}))
        .expect_message(json!({"jsonrpc":"2.0","id":"late","result":{"outcome":{"outcome":"cancelled"}}}))
        .respond("first", json!({"stopReason":"cancelled"}))
        .expect_request("next", "session/prompt", json!({"sessionId":"session-a"}))
        .respond("next", json!({"stopReason":"end_turn"}));
    let runtime = start_scripted_provider(script).await;
    let (first, cancel) = tokio::join!(runtime.prompt("session-a".into(), "first".into()), async {
        while !prompt_received.is_file() {
            tokio::task::yield_now().await;
        }
        runtime.cancel_active_prompt("session-a".into()).await
    });
    cancel.expect("explicit cancel reached the writer");
    assert_eq!(
        first.expect("first provider terminal").stop_reason,
        ProviderPromptStopReason::Cancelled
    );
    let next = runtime
        .prompt("session-a".into(), "next".into())
        .await
        .expect("provider got the next prompt without another cancel");
    assert_eq!(next.stop_reason, ProviderPromptStopReason::EndTurn);
    runtime.shutdown().await;
}

#[tokio::test]
async fn managed_acp_identical_callback_after_reply_is_refused_in_the_next_turn() {
    let root = tempfile::tempdir().expect("ACP fixture directory");
    let reused_sent = root.path().join("reused-request-sent");
    let diagnostics = root.path().join("wire-error");
    let permission_request = json!({"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{
        "sessionId":"session-a","toolCall":{"toolCallId":"same-tool","title":"Run"},
        "options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"}]
    }});
    let reply = json!({"jsonrpc":"2.0","id":7,"result":{"outcome":{"outcome":"cancelled"}}});
    let cancel =
        json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"session-a"}});
    let probe = json!({"jsonrpc":"2.0","id":"fixture-sync","method":"fixture/sync","params":{}});
    let probe_reply = json!({"jsonrpc":"2.0","id":"fixture-sync",
        "error":{"code":-32601,"message":"Method not found"}});
    let script = ready_script()
        .expect_request("first", "session/prompt", json!({"sessionId":"session-a"}))
        .send(permission_request.clone())
        .expect_message(reply.clone())
        .expect_message(cancel.clone())
        .respond("first", json!({"stopReason":"cancelled"}))
        .expect_request("second", "session/prompt", json!({"sessionId":"session-a"}))
        // A valid sibling makes the wrong build reply with a batch missing ID 7.
        .send(json!([permission_request, probe]))
        .write_marker(&reused_sent)
        .expect_message(json!([reply, probe_reply]))
        .expect_message(cancel)
        .respond("second", json!({"stopReason":"cancelled"}))
        .record_diagnostics(diagnostics.clone());
    let runtime = start_scripted_provider(script).await;

    let first = runtime
        .prompt("session-a".into(), "first".into())
        .await
        .expect("first provider terminal");
    assert_eq!(first.stop_reason, ProviderPromptStopReason::Cancelled);
    let second = runtime.prompt("session-a".into(), "second".into()).await;
    runtime.shutdown().await;

    assert!(
        reused_sent.is_file(),
        "the provider sent its second callback"
    );
    let second = second.unwrap_or_else(|error| {
        panic!("The identical callback reusing ID 7 needs a new refusal and exact cancel: {error:?}\n{}",
            std::fs::read_to_string(&diagnostics).unwrap_or_default())
    });
    assert_eq!(second.stop_reason, ProviderPromptStopReason::Cancelled);
    assert_eq!(
        second
            .permission_refusal_reason
            .as_ref()
            .map(ExternalProviderApprovalRefusalReason::code),
        Some("sessionWithoutApprovals")
    );
}

async fn assert_refusal_before_answer_model(method: &str, params: Value, refusal: Value) {
    let root = tempfile::tempdir().expect("ACP fixture directory");
    let diagnostics = root.path().join("diagnostics");
    let script =
        interaction_script(method, params, refusal, false).record_diagnostics(diagnostics.clone());
    let runtime = start_provider_for(script, method == "cursor/ask_question").await;

    let first = runtime
        .prompt("session-a".into(), "request".into())
        .await
        .unwrap_or_else(|error| {
            panic!(
                "{method} received no valid refusal and exact cancel: {error:?}\n{}",
                std::fs::read_to_string(&diagnostics).unwrap_or_default()
            )
        });
    assert_eq!(first.stop_reason, ProviderPromptStopReason::Cancelled);
    let next = runtime
        .prompt("session-a".into(), "next".into())
        .await
        .expect("next provider terminal");
    assert_eq!(next.stop_reason, ProviderPromptStopReason::EndTurn);
    assert_eq!(next.output, "next reply");
    runtime.shutdown().await;
}

#[tokio::test]
async fn managed_permission_reply_is_first_wire_frame_after_refusal() {
    assert_refusal_before_answer_model(
        "session/request_permission",
        json!({"sessionId":"session-a","toolCall":{"toolCallId":"interaction-tool","title":"Run"},
            "options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"}]}),
        json!({"outcome":{"outcome":"cancelled"}}),
    )
    .await;
}

#[tokio::test]
async fn managed_acp_empty_form_is_refused_and_cancelled_before_answer_model() {
    assert_refusal_before_answer_model(
        "elicitation/create",
        json!({"mode":"form","sessionId":"session-a","message":"Confirm",
            "requestedSchema":{"type":"object","properties":{}}}),
        json!({"action":"cancel"}),
    )
    .await;
}

#[tokio::test]
async fn managed_cursor_question_is_refused_and_cancelled_before_answer_model() {
    assert_refusal_before_answer_model(
        "cursor/ask_question",
        json!({"toolCallId":"interaction-tool","title":"Choose","questions":[
            {"id":"choice","prompt":"Proceed?","options":[]}
        ]}),
        json!({"outcome":{"outcome":"cancelled"}}),
    )
    .await;
}

#[tokio::test]
async fn standard_agent_answers_prompt_without_undeclared_extensions() {
    let mut script =
        ready_script().expect_request("prompt", "session/prompt", json!({"sessionId":"session-a"}));
    for method in [
        "cursor/ask_question",
        "cursor/create_plan",
        "cursor/update_todos",
    ] {
        script = script
            .send(json!({"jsonrpc":"2.0","id":method,"method":method,"params":{}}))
            .expect_message(json!({"jsonrpc":"2.0","id":method,
                "error":{"code":-32601,"message":"Method not found"}}));
    }
    let script = script
        .send(json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":"session-a","update":{
                "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"still here"}
            }
        }}))
        .respond("prompt", json!({"stopReason":"end_turn"}));
    let runtime = start_scripted_provider(script).await;
    let answer = runtime
        .prompt("session-a".into(), "hello".into())
        .await
        .expect("prompt");
    assert_eq!(answer.output, "still here");
    assert_eq!(answer.stop_reason, ProviderPromptStopReason::EndTurn);
    runtime.shutdown().await;
}
