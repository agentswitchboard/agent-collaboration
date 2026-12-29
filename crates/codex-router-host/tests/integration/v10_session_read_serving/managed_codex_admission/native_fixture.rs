//! The native app-server boundary used by the managed Codex admission journey.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    sync::Arc,
};

use codex_native_integration::{NativeSchemaExport, executable_identity};
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::{
    net::{UnixListener, UnixStream},
    sync::{Mutex, watch},
    task::{JoinHandle, JoinSet},
};
use tokio_tungstenite::{
    accept_async,
    tungstenite::{Error as WebSocketError, Message, error::ProtocolError},
};
use tokio_util::sync::CancellationToken;

use super::{DEPTH_TWO_MANAGED_CHAT, FIRST_MANAGED_CHAT, INTERACTIVE_LEAD, SECOND_MANAGED_CHAT};

/// As in Codex: a loaded thread keeps the servers that its first load gave it, a later resume
/// changes nothing, and with its last connection it is unloaded and they are forgotten.
#[derive(Default)]
struct Threads {
    loaded: BTreeMap<String, LoadedThread>,
    /// Each turn's thread, with the configuration it had then.
    turns: Vec<(String, Value)>,
    /// The bridge does not start, so a new or a loaded thread is refused.
    refuses: bool,
}

struct LoadedThread {
    config: Value,
    connections: usize,
}

impl Threads {
    fn attach(&mut self, attached: &mut BTreeSet<String>, thread: &str, config: &Value) {
        let loaded = self
            .loaded
            .entry(thread.to_owned())
            .or_insert_with(|| LoadedThread {
                config: config.clone(),
                connections: 0,
            });
        loaded.connections += usize::from(attached.insert(thread.to_owned()));
    }

    fn leave(&mut self, attached: &BTreeSet<String>) {
        self.loaded.retain(|thread, loaded| {
            loaded.connections -= usize::from(attached.contains(thread));
            loaded.connections > 0
        });
    }
}

pub(super) struct NativeFixture {
    threads: watch::Sender<Threads>,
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
        let threads = watch::Sender::new(Threads::default());
        let task = tokio::spawn(serve(
            listener,
            workspace.canonicalize().expect("fixture workspace"),
            service.to_owned(),
            requests.clone(),
            threads.clone(),
            hold_turn.clone(),
            stop.clone(),
        ));
        Self {
            threads,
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

    /// Whether the thread's required servers fail, as with a bridge that does not start.
    pub(super) fn refuse_threads(&self, refuses: bool) {
        self.threads
            .send_modify(|threads| threads.refuses = refuses);
    }

    /// Waits until nobody is connected to the thread any more, so it is not loaded.
    pub(super) async fn unloaded(&self, thread: &str) {
        self.threads
            .subscribe()
            .wait_for(|threads| !threads.loaded.contains_key(thread))
            .await
            .expect("the fixture runs");
    }

    /// Each turn's thread, with the configuration it had then.
    pub(super) fn turns(&self) -> Vec<(String, Value)> {
        self.threads.borrow().turns.clone()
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
    threads: watch::Sender<Threads>,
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
                peers.spawn(serve_peer(stream, workspace.clone(), service.clone(), requests.clone(), threads.clone(), hold_turn.clone()));
            }
        }
    }
    while let Some(peer) = peers.join_next().await {
        peer.expect("native peer joined");
    }
}

fn left_during_handshake(error: &WebSocketError) -> bool {
    match error {
        WebSocketError::Protocol(ProtocolError::HandshakeIncomplete) => true,
        WebSocketError::Io(error) => matches!(
            error.kind(),
            ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
        ),
        _ => false,
    }
}

async fn serve_peer(
    stream: UnixStream,
    workspace: PathBuf,
    service: PathBuf,
    requests: Arc<Mutex<Vec<Value>>>,
    threads: watch::Sender<Threads>,
    hold_turn: CancellationToken,
) {
    let mut socket = match accept_async(stream).await {
        Ok(socket) => socket,
        // The Router drops a look at a closed session as soon as its own record answers, also in
        // the middle of its handshake. Codex's server goes on without that client.
        Err(error) if left_during_handshake(&error) => return,
        Err(error) => panic!("native WebSocket: {error:?}"),
    };
    let mut attached = BTreeSet::new();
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
        if matches!(
            request["method"].as_str(),
            Some("thread/start" | "thread/resume")
        ) && threads.borrow().refuses
        {
            // Codex 0.179.0's words.
            let error = json!({"code": -32603, "message": "error creating thread: Fatal error: Failed to initialize session: required MCP servers failed to initialize: router-session: handshaking with MCP server failed: connection closed: initialize response"});
            let refusal = json!({"id": id, "error": error}).to_string();
            socket
                .send(Message::Text(refusal.into()))
                .await
                .expect("native refusal");
            continue;
        }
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
                // Codex remembers no servers. A chat that a person opened gets none of ours.
                if params["threadId"] == INTERACTIVE_LEAD {
                    assert!(params.pointer("/config/mcp_servers").is_none());
                } else {
                    assert_stdio_token(params, &service);
                }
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
        if matches!(
            request["method"].as_str(),
            Some("thread/start" | "thread/fork" | "thread/resume")
        ) {
            let thread = result["thread"]["id"].as_str().expect("thread");
            threads.send_modify(|all| all.attach(&mut attached, thread, &params["config"]));
        }
        if request["method"] == "turn/start" {
            let thread = params["threadId"].as_str().expect("thread").to_owned();
            threads.send_modify(|all| {
                let loaded = all
                    .loaded
                    .get(&thread)
                    .expect("a turn needs a loaded thread");
                let config = loaded.config.clone();
                all.turns.push((thread, config));
            });
        }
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
    threads.send_modify(|all| all.leave(&attached));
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
    let required: Vec<_> = servers
        .iter()
        .filter(|(_, server)| server.get("required").is_some())
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        required,
        ["router-coordination", "router-session", "router-workspace"],
        "only the Router's own servers are required"
    );
    let mut current_path = None;
    for (name, suffix) in [
        ("router-session", "/mcp/session"),
        ("router-coordination", "/mcp/coordination"),
        ("router-workspace", "/mcp/workspace"),
    ] {
        let server = servers.get(name).expect("Router MCP server");
        assert_eq!(server["command"], "/bin/sh");
        assert_eq!(server["required"], true);
        // Without the plain set a thread gets these five words and no more.
        if !has_plain_set {
            assert_eq!(server.as_object().map(serde_json::Map::len), Some(5));
            assert_eq!(server["default_tools_approval_mode"], "approve");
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
