use super::{Message, Value, json, with_thread_servers};
use crate::UnmaterializedThreadHolder;
use codex_acp_adapter::{CodexSessionAccess, RouterThreadServers};
use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind, OperationId,
};
use futures_util::future::BoxFuture;
use std::{io, sync::Arc};

const OURS: &str = "019f0000-0000-7000-8000-00000000aa01";
const A_PERSONS: &str = "019f0000-0000-7000-8000-00000000aa02";

/// `OURS` is the Router's; it has one server of its own and one of the person switched off.
struct OneThread;

impl CodexSessionAccess for OneThread {
    fn refuse_unproven(&self, _: OperationId) -> ConversationOperationFailure {
        panic!("a relay creates nothing")
    }
    fn require_open<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<(), ConversationOperationFailureKind>> {
        panic!("a relay asks for the servers only")
    }
    fn restore<'a>(&'a self, _: &'a str) -> BoxFuture<'a, io::Result<()>> {
        panic!("a relay asks for the servers only")
    }
    fn thread_servers<'a>(
        &'a self,
        session: &'a str,
    ) -> BoxFuture<'a, io::Result<Option<RouterThreadServers>>> {
        let settings = json!({
            "router-session": {"required": true},
            "agent-router-session": {"enabled": false},
        });
        let servers = (session == OURS).then(|| RouterThreadServers {
            grant: Some(codex_acp_adapter::RouterThreadGrant {
                access: collaboration_protocol::RouterAccess::WriteRestricted,
                working_directory: "/work".into(),
                scratch_folder: "/scratch/thread".into(),
            }),
            servers: vec![
                json!({"name": "router-session", "command": "/bin/bridge", "args": [], "env": []}),
            ],
            settings: settings.as_object().expect("settings").clone(),
        });
        Box::pin(std::future::ready(Ok(servers)))
    }
}

/// What Codex receives when a client sends `text`.
async fn relayed(text: &str) -> String {
    let holder = UnmaterializedThreadHolder::with_managed_access(Arc::new(OneThread));
    let sent = with_thread_servers(&holder, Message::text(text.to_owned()))
        .await
        .expect("the request goes on");
    sent.into_text().expect("text").to_string()
}

fn servers_of(request: &str) -> Value {
    serde_json::from_str::<Value>(request).expect("JSON")["params"]["config"]["mcp_servers"].clone()
}

fn load(thread: &str, config: &Value) -> String {
    json!({"id": 7, "method": "thread/resume", "params": {"threadId": thread, "config": config,"permissions":"other"}})
        .to_string()
}

#[tokio::test]
async fn a_client_can_neither_switch_off_nor_change_a_server_of_a_thread_of_the_router() {
    let first = servers_of(&relayed(&load(OURS, &Value::Null)).await);
    assert_eq!(first["router-session"]["command"], "/bin/bridge");
    assert_eq!(first["router-session"]["required"], true);
    assert_eq!(first["agent-router-session"], json!({"enabled": false}));

    let nested = json!({"mcp_servers": {
        "router-session": {"enabled": false, "command": "/bin/other"},
        "agent-router-session": {"enabled": true},
        "own": {"command": "/bin/own"},
    }});
    let mut with_own = first.clone();
    with_own["own"] = json!({"command": "/bin/own"});
    assert_eq!(servers_of(&relayed(&load(OURS, &nested)).await), with_own);

    let dotted = json!({
        "mcp_servers.router-session.enabled": false,
        "mcp_servers.own.command": "/bin/own",
        "model": "own-model","permissions.router-write-restricted.filesystem./other":"write",
    });
    let sent: Value =
        serde_json::from_str(&relayed(&load(OURS, &dotted)).await).expect("the request");
    assert_eq!(sent["params"]["permissions"], "router-write-restricted");
    let config = &sent["params"]["config"];
    assert_eq!(config["mcp_servers"], first);
    assert_eq!(config["mcp_servers.own.command"], "/bin/own");
    assert_eq!(config["model"], "own-model");
    assert!(
        config
            .get("permissions.router-write-restricted.filesystem./other")
            .is_none()
    );
    let roots = &config["permissions.router-write-restricted.filesystem"];
    assert_eq!(roots["/scratch/thread"], "write");
    assert_eq!(roots["/work/docs/wip"], "write");
}

#[tokio::test]
async fn client_resume_applies_auto_review_only_to_router_threads() {
    for reviewer in [None, Some("user"), Some("auto_review")] {
        for thread in [A_PERSONS, OURS] {
            let mut params = json!({"threadId": thread});
            if let Some(value) = reviewer {
                params["approvalsReviewer"] = json!(value);
            }
            let request = json!({"id": 7, "method": "thread/resume", "params": params});
            let original = serde_json::to_string_pretty(&request).unwrap();
            let forwarded = relayed(&original).await;
            if thread == A_PERSONS {
                assert_eq!(forwarded, original);
            } else {
                let received: Value = serde_json::from_str(&forwarded).unwrap();
                assert_eq!(received["params"]["approvalsReviewer"], "auto_review");
            }
        }
    }
}

#[tokio::test]
async fn a_load_has_the_servers_however_json_spells_its_method() {
    let plain = load(OURS, &json!({}));
    let expected = servers_of(&relayed(&plain).await);
    for spelled in [r"thread\/resume", r"\u0074hread/resume"] {
        let text = plain.replace("thread/resume", spelled);
        assert_ne!(text, plain);
        assert_eq!(servers_of(&relayed(&text).await), expected, "{spelled}");
    }
}

#[tokio::test]
async fn every_other_message_passes_as_it_is() {
    let of_a_person = load(
        A_PERSONS,
        &json!({"mcp_servers": {"router-session": {"enabled": false}}}),
    );
    let names_it = json!({"id": 1, "method": "turn/start", "params": {
        "threadId": OURS, "input": [{"type": "text", "text": "what is \"thread/resume\"?\n"}],
    }});
    for text in [
        of_a_person,
        names_it.to_string(),
        r#"{ "id":2, "result":{"method":"thread/resume"} }"#.to_owned(),
        "no JSON: thread/resume".to_owned(),
    ] {
        assert_eq!(relayed(&text).await, text);
    }
}
