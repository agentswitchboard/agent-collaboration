//! A thread that the Router starts or forks on the shared Codex server has one set of our
//! tools, also where the person's own settings have the plain one.
use super::*;
use serde_json::Value;

const PERSONS_OWN: &str = "[mcp_servers.agent-router-session]\ncommand = \"my-own\"\n";
pub(super) const PLAIN: &str = r#"[mcp_servers.agent-router-session]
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

    // Act: a thread beside the person's own server, then a fork of it and a thread beside the
    // plain set.
    let mut source = None;
    let with_prompt = PLAIN.replace("approve", "prompt");
    for (settings, operation, is_fork) in [
        (PERSONS_OWN, CREATE_FIRST, false),
        (with_prompt.as_str(), CREATE_SECOND, true),
        (with_prompt.as_str(), CREATE_DEPTH_TWO, false),
    ] {
        std::fs::write(codex_home.join("config.toml"), settings).expect("settings");
        let mut input = create_input(&lead, &stack.workspace, operation);
        if is_fork {
            // The model and the effort come from the source.
            input.fork = source.clone();
            (input.model, input.effort) = (None, None);
        }
        let created = ConversationClient::connect(&access, &lead.endpoint)
            .await
            .expect("Codex endpoint")
            .create(input, CALL_BUDGET)
            .await
            .expect("Codex create");
        let ConversationCreateOutcome::Created { target, .. } = created else {
            panic!("create did not settle: {created:?}");
        };
        source.get_or_insert(target.session_id);
    }

    // Assert
    let given: Vec<(Value, serde_json::Map<String, Value>)> = stack
        .native
        .requests()
        .await
        .iter()
        .filter(|request| request["method"] == "thread/start" || request["method"] == "thread/fork")
        .filter_map(|request| {
            let servers = request.pointer("/params/config/mcp_servers")?.as_object()?;
            Some((request["method"].clone(), servers.clone()))
        })
        .collect();
    let [(_, beside_persons_own), beside_plain @ ..] = given.as_slice() else {
        panic!("no thread was started");
    };
    let methods: Vec<_> = beside_plain.iter().map(|(method, _)| method).collect();
    assert_eq!(methods, ["thread/fork", "thread/start"]);
    // The fixture has checked the first one: our three servers, each with three words.
    assert_eq!(beside_persons_own.len(), 3);
    for server in ["router-session", "router-coordination", "router-workspace"] {
        assert_eq!(
            beside_persons_own[server]["default_tools_approval_mode"], "approve",
            "{server}"
        );
    }
    for (method, servers) in beside_plain {
        assert_eq!(servers.len(), 6, "{method}");
        for tools in ["session", "coordination", "workspace"] {
            assert_eq!(
                servers[&format!("agent-router-{tools}")],
                json!({"url": format!("http://127.0.0.1:19742/mcp/{tools}"), "enabled": false}),
                "{method}"
            );
            let own = &servers[&format!("router-{tools}")];
            assert!(
                own["url"].is_string() && own["http_headers"]["Authorization"].is_string(),
                "{method}"
            );
            assert!(own.get("command").is_none());
        }
        let session = &servers["router-session"];
        assert_eq!(session["disabled_tools"], json!(["conversation_close"]));
        assert_eq!(session["default_tools_approval_mode"], "prompt");
        let workspace = &servers["router-workspace"];
        assert_eq!(workspace["default_tools_approval_mode"], "approve");
    }
    runtime.shutdown().await.expect("Host shutdown");
    stack.native.close().await;
    stack.central.close().await.expect("Central shutdown");
}
