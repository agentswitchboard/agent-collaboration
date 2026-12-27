//! A thread that the Router starts on the shared Codex server has one set of our tools, also
//! where the person's own settings have the plain one.
use super::*;
use serde_json::Value;

const PERSONS_OWN: &str = "[mcp_servers.agent-router-session]\ncommand = \"my-own\"\n";
const PLAIN: &str = r#"[mcp_servers.agent-router-session]
url = "http://127.0.0.1:19742/mcp/session"
disabled_tools = ["conversation_close"]
default_tools_approval_mode = "approve"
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
        assert!(own["command"].is_string());
    }
    let session = &beside_plain["router-session"];
    assert_eq!(session["disabled_tools"], json!(["conversation_close"]));
    assert_eq!(session["default_tools_approval_mode"], "approve");
    let workspace = &beside_plain["router-workspace"];
    assert_eq!(workspace.get("default_tools_approval_mode"), None);
    runtime.shutdown().await.expect("Host shutdown");
    stack.native.close().await;
    stack.central.close().await.expect("Central shutdown");
}
