//! A Codex thread of the Router that is loaded again has the Router's tools as on its first day
//! (T-0317). Codex keeps no server with a thread, so what `thread/resume` carries is what the
//! thread has.
use super::personal_plain_set::PLAIN;
use super::{
    CALL_BUDGET, CREATE_FIRST, CREATE_SECOND, CollaborationAccess, CollaborationClient,
    CollaborationRuntime, ConversationClient, ConversationCreateOutcome, FIRST_MANAGED_CHAT,
    INTERACTIVE_LEAD, InteractiveSessionTokenFiles, ManagedCodexStack, ManagedSessionTokenFiles,
    SESSION_WORKSPACE, SessionRef, admit_lead, create_input, json, load,
};
use collaboration_protocol::{ConversationCloseRequest, ConversationReopenRequest, OperationId};
use serde_json::Value;

/// What Codex was given with the newest request of this kind for `session`.
async fn newest_config(stack: &ManagedCodexStack, method: &str, session: &str) -> Value {
    let requests = stack.native.requests().await;
    let newest = requests.iter().rev().find(|request| {
        request["method"] == method
            && (method == "thread/start" || request["params"]["threadId"] == session)
    });
    newest.expect("the request reached Codex")["params"]["config"].clone()
}

/// Our three servers, and the person's plain ones switched off.
pub(super) fn assert_has_our_set_once(config: &Value) {
    let servers = config["mcp_servers"]
        .as_object()
        .expect("the thread's servers");
    let names: std::collections::BTreeSet<_> = servers.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        std::collections::BTreeSet::from([
            "agent-router-coordination",
            "agent-router-session",
            "agent-router-workspace",
            "router-coordination",
            "router-session",
            "router-workspace",
        ])
    );
    for tools in ["session", "coordination", "workspace"] {
        assert_eq!(servers[&format!("agent-router-{tools}")]["enabled"], false);
    }
}

/// The thread has our set once, the person's plain set off, and its servers call as itself.
async fn assert_has_its_tools(stack: &ManagedCodexStack, first_day: &Value) {
    let config = newest_config(stack, "thread/resume", FIRST_MANAGED_CHAT).await;
    assert_has_our_set_once(&config);
    let requests = stack.native.requests().await;
    let resume = requests
        .iter()
        .rev()
        .find(|frame| {
            frame["method"] == "thread/resume" && frame["params"]["threadId"] == FIRST_MANAGED_CHAT
        })
        .expect("managed resume");
    assert_eq!(resume["params"]["permissions"], "router-workspace-write");
    let temp = first_day["shell_environment_policy.set.TMPDIR"]
        .as_str()
        .expect("created temporary directory");
    assert_eq!(config["shell_environment_policy.set.TMPDIR"], temp);
    let key = "permissions.router-workspace-write.filesystem";
    assert_eq!(config[key][temp], "write");
    let scratch = config["shell_environment_policy.set.UV_CACHE_DIR"]
        .as_str()
        .expect("session uv cache")
        .strip_suffix("/.cache/uv")
        .expect("uv cache under scratch");
    assert_ne!(scratch, temp);
    assert_eq!(config[key][scratch], "write");
    assert_eq!(config[key], first_day[key]);
    let servers = &config["mcp_servers"];
    for tools in ["session", "coordination", "workspace"] {
        let (given, first) = (
            &servers[&format!("router-{tools}")],
            &first_day["mcp_servers"][&format!("router-{tools}")],
        );
        assert!(given["url"].is_string() && first["url"].is_string());
        assert!(given.get("command").is_none() && given.get("args").is_none());
    }
    // What the person set on the plain server when the thread was loaded, not when it was new.
    assert_eq!(
        servers["router-session"]["disabled_tools"],
        json!(["conversation_close"])
    );
    let token = bearer(&servers["router-session"]);
    stack.assert_workspace_call(FIRST_MANAGED_CHAT, token).await;
}

/// A chat that a person opened, which the Router lets create sessions, and its token.
pub(super) async fn lead_with_token(
    stack: &ManagedCodexStack,
    runtime: &CollaborationRuntime,
) -> (SessionRef, zeroize::Zeroizing<String>) {
    stack.registration_hold.release.cancel();
    let (lead, _) = admit_lead(stack, runtime).await;
    let token = InteractiveSessionTokenFiles::new(stack.enrolled.root())
        .read(INTERACTIVE_LEAD)
        .expect("interactive file")
        .expect("interactive bearer");
    (lead, token)
}

/// A session that the Lead had the Router create in Codex.
pub(super) struct Created {
    pub(super) lead: SessionRef,
    pub(super) lead_token: zeroize::Zeroizing<String>,
    pub(super) target: SessionRef,
    /// What Codex was given with the new thread.
    first_day: Value,
}

impl Created {
    pub(super) async fn by_a_lead(
        stack: &ManagedCodexStack,
        runtime: &CollaborationRuntime,
    ) -> Self {
        let (lead, lead_token) = lead_with_token(stack, runtime).await;
        Self::by(stack, lead, lead_token, CREATE_FIRST).await
    }

    pub(super) async fn by(
        stack: &ManagedCodexStack,
        lead: SessionRef,
        lead_token: zeroize::Zeroizing<String>,
        operation: &str,
    ) -> Self {
        let access = CollaborationAccess::api_with_bearer_token(&stack.service, lead_token.clone());
        let created = ConversationClient::connect(&access, &lead.endpoint)
            .await
            .expect("Codex endpoint")
            .create(
                create_input(&lead, &stack.workspace, operation),
                CALL_BUDGET,
            )
            .await
            .expect("Codex create");
        let ConversationCreateOutcome::Created { target, .. } = created else {
            panic!("create did not settle: {created:?}");
        };
        let first_day = newest_config(stack, "thread/start", FIRST_MANAGED_CHAT).await;
        Self {
            lead,
            lead_token,
            target,
            first_day,
        }
    }

    async fn load(&self, stack: &ManagedCodexStack, target: &SessionRef) {
        let access =
            CollaborationAccess::api_with_bearer_token(&stack.service, self.lead_token.clone());
        load(&access, target.clone(), &self.lead, &stack.workspace).await;
    }

    /// What the file with the session's name holds.
    pub(super) fn credential(&self, stack: &ManagedCodexStack) -> Option<String> {
        ManagedSessionTokenFiles::new(&stack.service)
            .read(&String::from(self.target.session_id.clone()))
            .expect("token folder")
            .map(|token| token.to_string())
    }

    async fn parent(&self, stack: &ManagedCodexStack) -> CollaborationClient {
        CollaborationClient::connect_fixture(&stack.service, "reload", stack.clock.clone())
            .await
            .expect("session API")
            .with_bearer_token(self.lead_token.clone())
    }

    pub(super) async fn close(&self, stack: &ManagedCodexStack) {
        self.parent(stack)
            .await
            .close_provider_conversation(ConversationCloseRequest {
                operation_id: OperationId::generate(),
                target: self.target.clone(),
                generation: None,
                requested_by: self.lead.clone().into(),
                approver: self.lead.clone().into(),
            })
            .await
            .expect("closed");
    }

    pub(super) async fn reopen(&self, stack: &ManagedCodexStack) {
        self.parent(stack)
            .await
            .reopen_provider_conversation(ConversationReopenRequest {
                operation_id: OperationId::generate(),
                target: self.target.clone(),
                generation: None,
                requested_by: self.lead.clone().into(),
                approver: self.lead.clone().into(),
            })
            .await
            .expect("open again");
    }
}

pub(super) fn bearer(server: &Value) -> &str {
    server["http_headers"]["Authorization"]
        .as_str()
        .and_then(|v| v.strip_prefix("Bearer "))
        .expect("HTTP authorization")
}
pub(super) async fn latest_bearer(
    stack: &ManagedCodexStack,
    method: &str,
    id: &str,
) -> zeroize::Zeroizing<String> {
    let config = newest_config(stack, method, id).await;
    zeroize::Zeroizing::new(bearer(&config["mcp_servers"]["router-session"]).to_owned())
}
pub(super) async fn workspace_call(
    server: &Value,
    token: &str,
) -> Result<Value, reqwest::StatusCode> {
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("installed TLS provider");
    let request = json!({
        "jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"workspace_list","arguments":{
            "callerSessionId":FIRST_MANAGED_CHAT, "includeArchived":false,
            "cursor":{"order":"oldestFirst","position":null},"limit":20
        }}
    });
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("loopback HTTP client")
        .post(server["url"].as_str().expect("workspace URL"))
        .bearer_auth(token)
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-11-25")
        .header("Content-Type", "application/json")
        .body(request.to_string())
        .send()
        .await
        .expect("workspace request");
    if !response.status().is_success() {
        return Err(response.status());
    }
    let text = response.text().await.expect("workspace reply");
    Ok(text
        .lines()
        .filter_map(|line| {
            serde_json::from_str::<Value>(line.strip_prefix("data:").unwrap_or(line)).ok()
        })
        .find(|reply| reply["id"] == 1)
        .expect("MCP response"))
}

pub(super) async fn stop(stack: ManagedCodexStack, runtime: CollaborationRuntime) {
    runtime.shutdown().await.expect("Host shutdown");
    stack.native.close().await;
    stack.central.close().await.expect("Central shutdown");
}

#[tokio::test]
async fn a_thread_that_is_loaded_again_has_the_routers_tools_once_and_calls_as_itself() {
    // Arrange: a thread from a day when the person did not have the plain set.
    let stack = ManagedCodexStack::start().await;
    let runtime = stack.start_host().await;
    let session = Created::by_a_lead(&stack, &runtime).await;
    let codex_home = stack.enrolled.root().join("codex");
    std::fs::create_dir_all(&codex_home).expect("Codex home");
    std::fs::write(codex_home.join("config.toml"), PLAIN).expect("settings");
    // A restart of the Host makes the thread one that Codex has to load.
    runtime.shutdown().await.expect("first Host shutdown");
    let runtime = stack.start_host().await;

    // Act and assert: loaded after the restart.
    session.load(&stack, &session.target).await;
    assert_has_its_tools(&stack, &session.first_day).await;

    // Closed and opened again.
    session.close(&stack).await;
    session.reopen(&stack).await;
    session.load(&stack, &session.target).await;
    assert_has_its_tools(&stack, &session.first_day).await;

    // The person's own chat is attached with nothing new.
    session.load(&stack, &session.lead).await;
    let attached = newest_config(&stack, "thread/resume", INTERACTIVE_LEAD).await;
    assert_eq!(attached, Value::Null);
    let requests = stack.native.requests().await;
    let personal = requests
        .iter()
        .rev()
        .find(|frame| {
            frame["method"] == "thread/resume" && frame["params"]["threadId"] == INTERACTIVE_LEAD
        })
        .expect("personal load");
    assert!(personal["params"].get("permissions").is_none());

    stop(stack, runtime).await;
}

#[tokio::test]
async fn loaded_thread_keeps_its_bearer_until_host_restart() {
    let stack = ManagedCodexStack::start().await;
    let runtime = stack.start_host().await;
    let session = Created::by_a_lead(&stack, &runtime).await;
    let server = &session.first_day["mcp_servers"]["router-workspace"];
    let initial = bearer(server);
    assert!(session.credential(&stack).is_none());
    assert!(
        workspace_call(server, initial)
            .await
            .unwrap()
            .to_string()
            .contains(SESSION_WORKSPACE)
    );
    session.close(&stack).await;
    let closed = workspace_call(server, initial).await.unwrap();
    assert_eq!(
        closed["result"]["structuredContent"]["result"]["code"]["reason"],
        "sessionClosed"
    );
    session.reopen(&stack).await;
    session.load(&stack, &session.target).await;
    assert!(
        workspace_call(server, initial)
            .await
            .unwrap()
            .to_string()
            .contains(SESSION_WORKSPACE)
    );
    assert!(
        latest_bearer(&stack, "thread/resume", FIRST_MANAGED_CHAT)
            .await
            .as_str()
            == initial
    );
    runtime.shutdown().await.unwrap();
    let runtime = stack.start_host().await;
    session.load(&stack, &session.target).await;
    let config = newest_config(&stack, "thread/resume", FIRST_MANAGED_CHAT).await;
    let fresh = &config["mcp_servers"]["router-workspace"];
    assert!(bearer(fresh) != initial);
    assert_eq!(
        workspace_call(fresh, initial).await.unwrap_err(),
        reqwest::StatusCode::UNAUTHORIZED
    );
    assert!(
        workspace_call(fresh, bearer(fresh))
            .await
            .unwrap()
            .to_string()
            .contains(SESSION_WORKSPACE)
    );
    assert!(session.credential(&stack).is_none());
    stop(stack, runtime).await;
}

/// Two sessions that are loaded again each get the credential of their own, also when the
/// person's settings cannot be read then.
#[tokio::test]
async fn two_sessions_that_are_loaded_again_each_call_as_themselves() {
    let stack = ManagedCodexStack::start().await;
    let runtime = stack.start_host().await;
    let first = Created::by_a_lead(&stack, &runtime).await;
    let second = Created::by(
        &stack,
        first.lead.clone(),
        first.lead_token.clone(),
        CREATE_SECOND,
    )
    .await;
    let codex_home = stack.enrolled.root().join("codex");
    std::fs::create_dir_all(&codex_home).expect("Codex home");
    std::fs::write(codex_home.join("config.toml"), "[mcp_servers").expect("settings");
    runtime.shutdown().await.expect("first Host shutdown");
    let runtime = stack.start_host().await;

    let mut tokens = std::collections::BTreeSet::new();
    for session in [&first, &second] {
        let id = String::from(session.target.session_id.clone());
        first.load(&stack, &session.target).await;
        let config = newest_config(&stack, "thread/resume", &id).await;
        let token = bearer(&config["mcp_servers"]["router-session"]);
        stack.assert_workspace_call(&id, token).await;
        tokens.insert(token.to_owned());
    }

    assert_eq!(tokens.len(), 2);
    stop(stack, runtime).await;
}

async fn change_saved_session(stack: &ManagedCodexStack, statement: &'static str) {
    use sqlx::Connection;
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(stack.service.join("provider-operations.sqlite"));
    let mut database = sqlx::SqliteConnection::connect_with(&options)
        .await
        .expect("filled session database");
    let result = sqlx::query(statement)
        .bind(FIRST_MANAGED_CHAT)
        .execute(&mut database)
        .await
        .expect("change saved session");
    assert_eq!(result.rows_affected(), 1);
    database.close().await.expect("close session database");
}

#[tokio::test]
async fn a_saved_session_without_scratch_loads_with_a_private_folder_and_its_original_access() {
    use std::os::unix::fs::PermissionsExt;
    let stack = ManagedCodexStack::start().await;
    let runtime = stack.start_host().await;
    let session = Created::by_a_lead(&stack, &runtime).await;
    runtime.shutdown().await.expect("stop first Host");
    change_saved_session(&stack,"UPDATE provider_session_records SET scratch_folder=NULL WHERE target_session_id=? AND scratch_folder IS NOT NULL").await;
    let runtime = stack.start_host().await;
    session.load(&stack, &session.target).await;
    let config = newest_config(&stack, "thread/resume", FIRST_MANAGED_CHAT).await;
    let folder = stack
        .service
        .parent()
        .unwrap()
        .join("scratch")
        .join(format!("session-{FIRST_MANAGED_CHAT}"));
    let metadata = folder.metadata().expect("private fallback");
    assert!(metadata.is_dir());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
    let scratch = folder.canonicalize().unwrap();
    let temp = std::path::Path::new(
        config["shell_environment_policy.set.TMPDIR"]
            .as_str()
            .unwrap(),
    );
    let root = stack.service.parent().unwrap().canonicalize().unwrap();
    assert_eq!(temp.parent().unwrap(), root.join("t"));
    let name = temp.file_name().unwrap().to_str().unwrap();
    assert_eq!(name.len(), 12);
    assert!(
        name.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    let metadata = temp.symlink_metadata().unwrap();
    assert!(metadata.is_dir());
    assert_eq!(metadata.permissions().mode() & 0o7777, 0o700);
    assert_eq!(
        config["permissions.router-workspace-write.filesystem"][temp.to_str().unwrap()],
        "write"
    );
    assert_eq!(
        config["permissions.router-workspace-write.filesystem"][scratch.to_str().unwrap()],
        "write"
    );
    assert_eq!(config["default_permissions"], "router-workspace-write");
    assert!(config["mcp_servers"]["router-session"].is_object());
    stop(stack, runtime).await;
}

#[tokio::test]
async fn unreadable_access_refuses_a_managed_load_before_native_resume() {
    let stack = ManagedCodexStack::start().await;
    let runtime = stack.start_host().await;
    let session = Created::by_a_lead(&stack, &runtime).await;
    runtime.shutdown().await.expect("stop first Host");
    let runtime = stack.start_host().await;
    change_saved_session(
        &stack,
        "UPDATE provider_session_records SET requested_policy_json='{}' WHERE target_session_id=?",
    )
    .await;
    let access =
        CollaborationAccess::api_with_bearer_token(&stack.service, session.lead_token.clone());
    let before = stack.native.requests().await.len();
    let result =
        collaboration_client::NativeObservation::attach(&access, session.target.clone()).await;
    assert!(
        result.is_err(),
        "unreadable grant was treated as a personal chat"
    );
    assert!(
        stack.native.requests().await[before..]
            .iter()
            .all(|frame| frame["method"] != "thread/resume")
    );
    stop(stack, runtime).await;
}

#[tokio::test]
async fn a_workspace_write_load_request_keeps_the_registered_restricted_profile() {
    let stack = ManagedCodexStack::start().await;
    let runtime = stack.start_host().await;
    let (lead, token) = lead_with_token(&stack, &runtime).await;
    let access = CollaborationAccess::api_with_bearer_token(&stack.service, token);
    let mut input = create_input(&lead, &stack.workspace, CREATE_FIRST);
    input.access = collaboration_protocol::RouterAccess::WriteRestricted;
    let created = ConversationClient::connect(&access, &lead.endpoint)
        .await
        .expect("endpoint")
        .create(input, CALL_BUDGET)
        .await
        .expect("restricted create");
    let ConversationCreateOutcome::Created { target, .. } = created else {
        panic!("create did not settle")
    };
    let first = newest_config(&stack, "thread/start", FIRST_MANAGED_CHAT).await;
    runtime.shutdown().await.expect("first Host shutdown");
    let runtime = stack.start_host().await;
    load(&access, target, &lead, &stack.workspace).await;
    let requests = stack.native.requests().await;
    let resume = &requests
        .iter()
        .rev()
        .find(|frame| {
            frame["method"] == "thread/resume" && frame["params"]["threadId"] == FIRST_MANAGED_CHAT
        })
        .expect("managed resume")["params"];
    assert_eq!(resume["permissions"], "router-write-restricted");
    let config = &resume["config"];
    let key = "permissions.router-write-restricted.filesystem";
    assert!(config[key].is_object());
    assert_eq!(config[key], first[key]);
    assert!(config["mcp_servers"]["router-session"].is_object());
    assert!(config.get("shell_environment_policy.set.TMPDIR").is_none());
    stop(stack, runtime).await;
}
