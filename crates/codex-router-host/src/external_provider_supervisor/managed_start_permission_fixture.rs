//! Scripted permission callbacks and the registered prompt control for V14.

use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use serde_json::json;

pub(super) const PROVISIONAL_PERMISSION_TITLE: &str = "pending registration tool payload canary";

pub(super) fn provisional_permission_provider(
    root: &std::path::Path,
) -> crate::ExternalProviderLaunch {
    let config = json!({"configOptions":[{
        "id":"mode","name":"Mode","category":"mode","type":"select","currentValue":"plan",
        "options":[{"value":"plan","name":"Plan"},{"value":"default","name":"Default"}]
    }]});
    let mut created = config.clone();
    created["sessionId"] = json!("fixture-session-1");
    created["configOptions"][0]["currentValue"] = json!("default");
    AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion":1}))
        .respond(
            "init",
            json!({"protocolVersion":1,"agentCapabilities":{},
            "agentInfo":{"name":"provisional-permission-fixture","version":"1"}}),
        )
        .expect_recorded_request(
            "start",
            "session/new",
            json!({}),
            &root.join("provider-creation.jsonl"),
        )
        .send(provisional_permission_request(
            "permission-before-id",
            "pending",
        ))
        .expect_message(not_registered_reply("permission-before-id"))
        .respond("start", created)
        .wait_for_socket_signal(&root.join("ask.sock"))
        .send(provisional_permission_request(
            "provisional-permission",
            "fixture-session-1",
        ))
        .expect_message(not_registered_reply("provisional-permission"))
        // A second request may reuse its wire ID after the reply. Its own
        // unknown session must drive the answer, with no cached prior refusal.
        .send(provisional_permission_request(
            "provisional-permission",
            "unrelated-session",
        ))
        .expect_message(json!({"jsonrpc":"2.0","id":"provisional-permission",
            "error":{"code":-32601,"message":"Method not found"}}))
        .write_marker(&root.join("permission-cancelled"))
        .expect_request(
            "mode",
            "session/set_config_option",
            json!({
            "sessionId":"fixture-session-1","configId":"mode","value":"plan"}),
        )
        .respond("mode", config)
        .expect_terminal_request(
            "prompt",
            "session/prompt",
            json!({"sessionId":"fixture-session-1"}),
        )
        .send(json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":"fixture-session-1","update":{"sessionUpdate":"agent_message_chunk",
                "content":{"type":"text","text":"Registered reply"}}}}))
        .respond("prompt", json!({"stopReason":"end_turn"}))
        .record_diagnostics(root.join("permission-fixture-error"))
        .launch()
}

fn provisional_permission_request(id: &str, session_id: &str) -> serde_json::Value {
    json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission",
        "params":{"sessionId":session_id,
            "toolCall":{"toolCallId":id,"title":PROVISIONAL_PERMISSION_TITLE,"kind":"execute"},
            "options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"}]}})
}

fn not_registered_reply(id: &str) -> serde_json::Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32800,"message":"not registered yet"}})
}

pub(super) fn assert_fixture_healthy(root: &std::path::Path) {
    let diagnostics = root.join("permission-fixture-error");
    assert!(
        !diagnostics.exists(),
        "{}",
        std::fs::read_to_string(diagnostics).unwrap()
    );
}

pub(super) async fn reject_fixture_mismatch(root: &std::path::Path) {
    loop {
        assert_fixture_healthy(root);
        tokio::task::yield_now().await;
    }
}

pub(super) async fn assert_provisional_permission_refused(
    root: &std::path::Path,
    release_permission: &tokio::net::UnixListener,
    runtime: &crate::ExternalProviderRuntime,
) {
    let (fixture, _) = release_permission.accept().await.unwrap();
    drop(fixture);
    while !root.join("permission-cancelled").exists() {
        assert_fixture_healthy(root);
        tokio::task::yield_now().await;
    }
    let permission = runtime.permission_observation();
    assert_eq!(
        permission.request_count, 0,
        "the refusal bypasses approval dispatch"
    );
    assert_eq!(permission.last_outcome, None);
    assert_eq!(runtime.active_approval_count(), 0);
}

pub(super) fn assert_no_retained_permission(bytes: &[u8]) {
    assert!(
        !bytes
            .windows(PROVISIONAL_PERMISSION_TITLE.len())
            .any(|window| window == PROVISIONAL_PERMISSION_TITLE.as_bytes()),
        "the provisional approval offer must not be retained"
    );
}
