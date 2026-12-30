#![cfg(test)]

use claude_sdk_harness::{
    ClaudeSdkClient,
    client::Launch,
    item_projection::Projection,
    protocol::{BridgeError, Method, Notice},
    settings_catalog::Settings,
};
use router_clock::ManualClock;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use uuid::Uuid;
fn launch() -> Launch {
    Launch {
        node: "node".into(),
        sdk: Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../providers/claude-sdk/fake-sdk.ts")
            .canonicalize()
            .unwrap(),
        clear_environment: false,
        environment: Default::default(),
    }
}
fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new("2026-01-01T00:00:00Z".parse().unwrap()))
}
async fn client() -> ClaudeSdkClient {
    ClaudeSdkClient::connect(&launch(), clock()).await.unwrap()
}
fn id() -> String {
    Uuid::now_v7().to_string()
}
fn prompt(session: &str, text: &str) -> Value {
    json!({"sessionId":session,"messageUuid":id(),"contentBlocks":[{"type":"text","text":text}]})
}
#[tokio::test]
async fn load_replay_and_controls() {
    let mut c = client().await;
    let session = id();
    for kind in ["create", "load", "resume"] {
        let opened = c
            .call(
                Method::Open,
                json!({"sessionId":session,"kind":kind,"cwd":"/work","permissionMode":"plan"}),
            )
            .await
            .unwrap();
        assert_eq!(opened["sessionId"], session);
        if kind == "load" {
            let n = c.next_event().await.unwrap();
            assert_eq!(n.method, Notice::Replay);
            assert_eq!(n.params["message"]["content"][0]["text"], "history");
        }
        assert_eq!(
            c.call(
                Method::SetSetting,
                json!({"sessionId":session,"kind":"model","value":"sonnet"})
            )
            .await
            .unwrap()["value"],
            "claude-sonnet-5-6"
        );
        assert_eq!(
            c.call(
                Method::Rewind,
                json!({"sessionId":session,"userMessageId":id(),"dryRun":true})
            )
            .await
            .unwrap()["canRewind"],
            true
        );
        assert_eq!(
            c.call(Method::Close, json!({"sessionId":session}))
                .await
                .unwrap()["closed"],
            true
        );
    }
    let fork = c
        .call(
            Method::Fork,
            json!({"parentSessionId":session,"cwd":"/work"}),
        )
        .await
        .unwrap();
    for method in [Method::Rename, Method::Delete] {
        c.call(
            method,
            json!({"sessionId":fork["sessionId"],"cwd":"/work","title":"test"}),
        )
        .await
        .unwrap();
    }
    let reply = c
        .call(
            Method::SideQuestion,
            json!({"parentSessionId":session,"cwd":"/work","question":"hey"}),
        )
        .await
        .unwrap();
    assert_eq!(reply["answer"], "side answer");
    let created = c.next_event().await.unwrap();
    let deleted = c.next_event().await.unwrap();
    assert_eq!(
        (created.method, deleted.method),
        (Notice::ForkCreated, Notice::ForkDeleted)
    );
    assert_eq!(created.params, deleted.params);
    c.shutdown().await
}
#[tokio::test]
async fn live_steer_drift_and_items() {
    let mut c = client().await;
    let session = id();
    let mut settings: Settings = serde_json::from_value(
        c.call(
            Method::Open,
            json!({"kind":"resume","sessionId":session,"cwd":"/work","permissionMode":"plan"}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        c.call(Method::Steer, prompt(&session, "idle"))
            .await
            .unwrap()["outcome"],
        "needsPrompt"
    );
    let held = c
        .call(Method::Prompt, prompt(&session, "hold"))
        .await
        .unwrap();
    assert_eq!(c.next_event().await.unwrap().method, Notice::Init);
    let steer = c
        .call(Method::Steer, prompt(&session, "continue"))
        .await
        .unwrap();
    assert_eq!(steer["outcome"], "enqueued");
    let mut p = Projection::default();
    let mut items = vec![];
    loop {
        let n = c.next_event().await.unwrap();
        settings.reconcile(&n);
        items.extend(p.observe(&n));
        if n.method == Notice::Result {
            assert_eq!(n.params["stop_reason"], "end_turn");
            assert_eq!(
                n.params["user_message_uuids"],
                json!([held["messageUuid"], steer["messageUuid"]])
            );
            break;
        }
    }
    assert_eq!(
        settings.catalogue().effective_settings().model.as_deref(),
        Some("claude-sonnet-5-6")
    );
    let draft = format!("{items:?}");
    for token in [
        "Drafted",
        "Shell",
        "Thinking",
        "Completed",
        "echo hi",
        "stdout",
        "Cost",
        "structured_output",
    ] {
        assert!(draft.contains(token), "{token}");
    }
    c.shutdown().await;
}
#[tokio::test]
async fn refuses_defaults_and_closes_live_run() {
    let mut c = client().await;
    let session = id();
    assert!(matches!(
        c.call(
            Method::Open,
            json!({"kind":"load","sessionId":session,"cwd":"/unsafe"})
        )
        .await,
        Err(BridgeError::Unauthorized(_))
    ));
    for trigger in ["unsafe-init", "unsafe-status"] {
        c.call(
            Method::Open,
            json!({"kind":"resume","sessionId":session,"cwd":"/work"}),
        )
        .await
        .unwrap();
        c.call(Method::Prompt, prompt(&session, trigger))
            .await
            .unwrap();
        while c.next_event().await.unwrap().method != Notice::Unauthorized {}
        assert!(
            c.call(Method::Prompt, prompt(&session, "again"))
                .await
                .is_err()
        );
    }
    c.shutdown().await
}

mod m3_examples;
mod owner;

mod transport_bounds;

#[tokio::test]
async fn interrupt_removes_the_sdk_queued_steer_before_the_next_prompt() {
    let mut bridge = client().await;
    let session = id();
    bridge
        .call(
            Method::Open,
            json!({"kind":"create","sessionId":session,"cwd":"/queued-steer"}),
        )
        .await
        .unwrap();
    let held = bridge
        .call(Method::Prompt, prompt(&session, "hold"))
        .await
        .unwrap();
    while bridge.next_event().await.unwrap().method != Notice::Partial {}
    let steer = bridge
        .call(Method::Steer, prompt(&session, "deferred"))
        .await
        .unwrap();
    assert_eq!(steer["outcome"], "enqueued");
    let queued = bridge.next_event().await.unwrap();
    assert_eq!(queued.method, Notice::Task);
    assert_eq!(queued.params["subtype"], "task_progress");

    let receipt = bridge
        .call(Method::Interrupt, json!({"sessionId": session}))
        .await
        .unwrap();
    assert_eq!(receipt["stillQueued"], json!([]));
    assert_eq!(receipt["cancelled"], json!([steer["messageUuid"]]));
    loop {
        let event = bridge.next_event().await.unwrap();
        if event.method == Notice::Result {
            assert_eq!(event.params["terminal_reason"], "aborted_tools");
            assert_eq!(
                event.params["user_message_uuids"],
                json!([held["messageUuid"]])
            );
            break;
        }
    }
    let next = bridge
        .call(Method::Prompt, prompt(&session, "continue"))
        .await
        .unwrap();
    loop {
        let event = bridge.next_event().await.unwrap();
        if event.method == Notice::StateChanged && event.params["state"] == "idle" {
            assert_eq!(event.params["orphanedMessageUuids"], json!([]));
        }
        if event.method == Notice::Result {
            assert_eq!(
                event.params["user_message_uuids"],
                json!([next["messageUuid"]])
            );
            assert_eq!(event.params["result"], "done");
            break;
        }
    }
    bridge.shutdown().await;
}
