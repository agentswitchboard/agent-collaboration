//! The native app-server boundary used by the managed Codex admission journey.

use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    sync::Arc,
};

use codex_native_integration::{NativeSchemaExport, executable_identity};
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::{
    net::{UnixListener, UnixStream},
    sync::Mutex,
    task::{JoinHandle, JoinSet},
};
use tokio_tungstenite::{accept_async, tungstenite::Message};
use tokio_util::sync::CancellationToken;

use super::{DEPTH_TWO_MANAGED_CHAT, FIRST_MANAGED_CHAT, SECOND_MANAGED_CHAT};

pub(super) struct NativeFixture {
    pub(super) export: Arc<NativeSchemaExport>,
    requests: Arc<Mutex<Vec<Value>>>,
    hold_turn: CancellationToken,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

impl NativeFixture {
    pub(super) async fn start(root: &Path, workspace: &Path, service: &Path) -> Self {
        let export = generate_schema(root).await;
        let listener = UnixListener::bind(root.join("b.sock")).expect("native socket");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = CancellationToken::new();
        let hold_turn = CancellationToken::new();
        let task = tokio::spawn(serve(
            listener,
            workspace.canonicalize().expect("fixture workspace"),
            service.to_owned(),
            requests.clone(),
            hold_turn.clone(),
            stop.clone(),
        ));
        Self {
            export,
            requests,
            hold_turn,
            stop,
            task,
        }
    }

    pub(super) fn hold_turn(&self) {
        self.hold_turn.cancel();
    }

    pub(super) async fn requests(&self) -> Vec<Value> {
        self.requests.lock().await.clone()
    }

    pub(super) async fn close(self) {
        self.stop.cancel();
        self.task.await.expect("native fixture joined");
    }
}

async fn generate_schema(root: &Path) -> Arc<NativeSchemaExport> {
    let mut definitions = serde_json::Map::new();
    for name in [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadFork",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
    ] {
        definitions.insert(format!("{name}Params"), json!({"type":"object"}));
        definitions.insert(format!("{name}Response"), json!({"type":"object"}));
    }
    let schema = json!({"definitions": {
        "v2": definitions,
        "ServerRequest": {"type":"object","required":["id","method","params"]},
        "ServerNotification": {"type":"object","required":["method","params"]},
    }});
    let generator = root.join("schema-generator");
    std::fs::write(
        &generator,
        format!("#!/bin/sh\ncat > \"$5/codex_app_server_protocol.schemas.json\" <<'SCHEMA'\n{schema}\nSCHEMA\n"),
    )
    .expect("schema generator");
    std::fs::set_permissions(&generator, std::fs::Permissions::from_mode(0o700))
        .expect("executable schema generator");
    let identity = executable_identity(&generator)
        .await
        .expect("fixture executable");
    Arc::new(
        NativeSchemaExport::generate(&identity, &root.join("schema"))
            .await
            .expect("fixture native schema"),
    )
}

async fn serve(
    listener: UnixListener,
    workspace: PathBuf,
    service: PathBuf,
    requests: Arc<Mutex<Vec<Value>>>,
    hold_turn: CancellationToken,
    stop: CancellationToken,
) {
    let mut peers = JoinSet::new();
    loop {
        tokio::select! {
            () = stop.cancelled() => break,
            peer = peers.join_next(), if !peers.is_empty() => {
                peer.expect("native peer task").expect("native peer joined");
            }
            accepted = listener.accept() => {
                let (stream, _) = accepted.expect("native client socket");
                peers.spawn(serve_peer(stream, workspace.clone(), service.clone(), requests.clone(), hold_turn.clone()));
            }
        }
    }
    while let Some(peer) = peers.join_next().await {
        peer.expect("native peer joined");
    }
}

async fn serve_peer(
    stream: UnixStream,
    workspace: PathBuf,
    service: PathBuf,
    requests: Arc<Mutex<Vec<Value>>>,
    hold_turn: CancellationToken,
) {
    let mut socket = accept_async(stream).await.expect("native WebSocket");
    while let Some(Ok(Message::Text(text))) = socket.next().await {
        let request: Value = serde_json::from_str(&text).expect("native request");
        assert!(
            !text.contains(interactive_session_token_file::TOKEN_PREFIX),
            "native frame carried a plaintext bearer"
        );
        let Some(id) = request.get("id") else {
            continue;
        };
        let params = &request["params"];
        let mut wire = requests.lock().await;
        let started = wire
            .iter()
            .filter(|frame| frame["method"] == "thread/start")
            .count();
        let fork_count = wire
            .iter()
            .filter(|frame| frame["method"] == "thread/fork")
            .count();
        wire.push(request.clone());
        drop(wire);
        let thread = |id: &Value| json!({"id":id,"cwd":workspace,"status":{"type":"idle"},"turns":[],"model":"gpt-5.6-sol","reasoningEffort":"medium","createdAt":1});
        let result = match request["method"].as_str() {
            Some("initialize") => json!({}),
            Some("thread/loaded/list") => {
                let loaded: std::collections::BTreeSet<_> = requests
                    .lock()
                    .await
                    .iter()
                    .filter(|frame| frame["method"] == "thread/resume")
                    .filter_map(|frame| frame["params"]["threadId"].as_str().map(str::to_owned))
                    .collect();
                json!({"data": loaded})
            }
            Some("thread/start") => {
                let session = match started {
                    0 => FIRST_MANAGED_CHAT,
                    1 => DEPTH_TWO_MANAGED_CHAT,
                    2 => SECOND_MANAGED_CHAT,
                    _ => panic!("an extra native start was dispatched"),
                };
                assert_stdio_token(params, &service);
                json!({"thread":thread(&json!(session)),"cwd":workspace,"model":params["model"],"reasoningEffort":"medium"})
            }
            Some("thread/fork") => {
                assert_eq!(started, 1, "the source must have been created exactly once");
                assert_eq!(params["threadId"], FIRST_MANAGED_CHAT);
                assert_eq!(params["excludeTurns"], true);
                assert_eq!(params["model"], "gpt-5.6-sol");
                assert_eq!(params["config"]["model_reasoning_effort"], "medium");
                assert_stdio_token(params, &service);
                let child = match fork_count {
                    0 => SECOND_MANAGED_CHAT,
                    1 => DEPTH_TWO_MANAGED_CHAT,
                    _ => panic!("a fork was replayed"),
                };
                json!({"thread":thread(&json!(child)),"cwd":workspace,"model":params["model"],"reasoningEffort":"medium"})
            }
            Some("thread/resume") => {
                assert!(params.pointer("/config/mcp_servers").is_none());
                json!({"thread":thread(&params["threadId"]),"cwd":workspace})
            }
            Some("thread/read") => json!({"thread":thread(&params["threadId"])}),
            Some("turn/start") => {
                let session = if started == 1 {
                    FIRST_MANAGED_CHAT
                } else {
                    SECOND_MANAGED_CHAT
                };
                assert_eq!(params["threadId"], session);
                let files = interactive_session_token_file::ManagedSessionTokenFiles::new(&service);
                assert!(
                    files.read(session).expect("managed token file").is_some(),
                    "the composite prompt reached Codex before bearer activation"
                );
                if hold_turn.is_cancelled() {
                    continue;
                }
                json!({"turn":{"id":"fixture-turn","items":[],"status":"inProgress"}})
            }
            _ => panic!("unexpected native method: {}", request["method"]),
        };
        socket
            .send(Message::Text(
                json!({"id":id,"result":result}).to_string().into(),
            ))
            .await
            .expect("native reply");
        if request["method"] == "turn/start" {
            let prompt = params["input"][0]["text"].as_str().unwrap_or_default();
            if prompt == "remote check" || prompt.len() > 128 * 1024 {
                let answer = if prompt == "remote check" {
                    "verified remote turn".to_owned()
                } else {
                    prompt.repeat(3)
                };
                socket.send(Message::Text(json!({"method":"item/completed","params":{"threadId":params["threadId"],"turnId":"fixture-turn","item":{"type":"agentMessage","id":"reply","phase":"final_answer","text":answer}}}).to_string().into())).await.expect("native answer");
            }
            socket.send(Message::Text(json!({
                "method":"turn/completed",
                "params":{"threadId":params["threadId"],"turn":{"id":"fixture-turn","items":[],"status":"completed"}},
            }).to_string().into())).await.expect("native completed turn");
        }
    }
}

fn assert_stdio_token(params: &Value, service: &Path) {
    let servers = params
        .pointer("/config/mcp_servers")
        .and_then(Value::as_object)
        .expect("Router stdio MCP servers");
    // The person's own settings can have the plain set, which this thread has switched off.
    let has_plain_set = servers.contains_key("agent-router-session");
    assert_eq!(servers.len(), if has_plain_set { 6 } else { 3 });
    let tokens = service
        .join("mcp-tokens")
        .canonicalize()
        .expect("token directory");
    let mut current_path = None;
    for (name, suffix) in [
        ("router-session", "/mcp/session"),
        ("router-coordination", "/mcp/coordination"),
        ("router-workspace", "/mcp/workspace"),
    ] {
        let server = servers.get(name).expect("Router MCP server");
        assert_eq!(server["command"], "/bin/sh");
        // Without the plain set a thread gets these three words and no more.
        if !has_plain_set {
            assert_eq!(server.as_object().map(serde_json::Map::len), Some(3));
        }
        assert_eq!(server["env"], json!({}));
        let args = server["args"].as_array().expect("bridge arguments");
        let [command, url_flag, url, token_flag, path] = args.as_slice() else {
            panic!("expected the bridge command, URL and bearer file");
        };
        assert_eq!(command, "mcp-stdio-bridge");
        assert_eq!(url_flag, "--url");
        assert!(url.as_str().expect("URL").ends_with(suffix));
        assert_eq!(token_flag, "--bearer-token-file");
        let path = Path::new(path.as_str().expect("token file argument"));
        assert!(path.is_absolute());
        assert_eq!(
            path.canonicalize().expect("live staged bearer").parent(),
            Some(tokens.as_path())
        );
        assert_eq!(
            path.symlink_metadata()
                .expect("staged bearer mode")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        if let Some(current) = current_path {
            assert_eq!(path, current);
        } else {
            current_path = Some(path);
        }
    }
}
