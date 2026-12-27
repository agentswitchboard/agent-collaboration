//! The plain set in the person's own programs: the Host puts it there, and a thread that the
//! Router starts on the shared Codex server still has only one set.
use super::*;
use futures_util::future::BoxFuture;
use serde_json::Value;
use switchboard_harness_setup::{ClaudeServers, PersonalSettings};

const PERSONS_OWN: &str = "[mcp_servers.agent-router-session]\ncommand = \"my-own\"\n";
const PLAIN: &str = r#"[mcp_servers.agent-router-session]
url = "http://127.0.0.1:19742/mcp/session"
disabled_tools = ["conversation_close"]
[mcp_servers.agent-router-coordination]
url = "http://127.0.0.1:19742/mcp/coordination"
[mcp_servers.agent-router-workspace]
url = "http://127.0.0.1:19742/mcp/workspace"
"#;

#[tokio::test]
async fn a_thread_on_the_shared_server_has_one_set_whatever_the_persons_settings_have() {
    // Arrange
    let stack = ManagedCodexStack::start().await;
    stack.registration_hold.release.cancel();
    let runtime = stack.start_host().await;
    let (lead, _) = admit_lead(&stack, &runtime).await;
    let token = InteractiveSessionTokenFiles::new(stack.enrolled.root())
        .read(INTERACTIVE_LEAD)
        .expect("interactive file")
        .expect("interactive bearer");
    let access = CollaborationAccess::api_with_bearer_token(&stack.service, token);
    let codex_home = stack.enrolled.root().join("codex");
    std::fs::create_dir_all(&codex_home).expect("Codex home");

    // Act
    for (settings, operation) in [(PERSONS_OWN, CREATE_FIRST), (PLAIN, CREATE_SECOND)] {
        std::fs::write(codex_home.join("config.toml"), settings).expect("settings");
        let created = ConversationClient::connect(&access, &lead.endpoint)
            .await
            .expect("Codex endpoint")
            .create(
                create_input(&lead, &stack.workspace, operation),
                CALL_BUDGET,
            )
            .await
            .expect("Codex create");
        assert!(matches!(created, ConversationCreateOutcome::Created { .. }));
    }

    // Assert
    let given: Vec<serde_json::Map<String, Value>> = stack
        .native
        .requests()
        .await
        .iter()
        .filter(|request| request["method"] == "thread/start")
        .filter_map(|request| request.pointer("/params/config/mcp_servers")?.as_object())
        .cloned()
        .collect();
    let [beside_persons_own, beside_plain] = given.as_slice() else {
        panic!("two threads were started");
    };
    // The fixture has checked the first one: our three servers, each with three words.
    assert_eq!(beside_persons_own.len(), 3);
    assert_eq!(beside_plain.len(), 6);
    for tools in ["session", "coordination", "workspace"] {
        assert_eq!(
            beside_plain[&format!("agent-router-{tools}")],
            json!({"url": format!("http://127.0.0.1:19742/mcp/{tools}"), "enabled": false})
        );
        let own = &beside_plain[&format!("router-{tools}")];
        assert_eq!(own["default_tools_approval_mode"], "approve");
        assert!(own["command"].is_string());
    }
    assert_eq!(
        beside_plain["router-session"]["disabled_tools"],
        json!(["conversation_close"])
    );
    runtime.shutdown().await.expect("Host shutdown");
    stack.native.close().await;
    stack.central.close().await.expect("Central shutdown");
}

/// Tells of each server that Claude is asked to add.
struct ToldServers(tokio::sync::mpsc::UnboundedSender<(String, Value)>);

impl ClaudeServers for ToldServers {
    fn add<'a>(&'a self, name: &'a str, server: &'a Value) -> BoxFuture<'a, Result<(), String>> {
        let told = self.0.send((name.to_owned(), server.clone()));
        Box::pin(std::future::ready(told.map_err(|error| error.to_string())))
    }
    fn remove<'a>(&'a self, _name: &'a str) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(std::future::ready(Err("nothing is there".to_owned())))
    }
}

#[tokio::test]
async fn an_enrolled_host_sets_up_the_persons_programs_with_its_own_address() {
    // Arrange
    let stack = ManagedCodexStack::start().await;
    let home = stack.root.path().join("home");
    std::fs::create_dir_all(home.join(".claude")).expect("Claude was used here");
    let mut runtime = stack.start_host().await;
    let (told, mut servers) = tokio::sync::mpsc::unbounded_channel();

    // Act
    runtime.start_harness_setup(
        stack.enrolled.root().to_owned(),
        PersonalSettings::in_home(home),
        Arc::new(ToldServers(told)),
    );
    let mut added = Vec::new();
    while added.len() < 3 {
        added.push(servers.recv().await.expect("the setup asks Claude"));
    }

    // Assert
    let http = reqwest::Client::new();
    for ((name, server), tools) in added.iter().zip(["session", "coordination", "workspace"]) {
        assert_eq!(name, &format!("agent-router-{tools}"));
        assert_eq!(server["type"], "http");
        let url = server["url"].as_str().expect("an address");
        assert!(url.ends_with(&format!("/mcp/{tools}")), "{url}");
        // The Router that runs now answers there.
        let answer = http.get(url).send().await.expect("this Router listens");
        assert_ne!(answer.status(), reqwest::StatusCode::NOT_FOUND);
    }
    runtime.shutdown().await.expect("Host shutdown");
    stack.native.close().await;
    stack.central.close().await.expect("Central shutdown");
}
