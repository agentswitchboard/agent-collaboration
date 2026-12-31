//! Library integration with real Codex. The loopback model and the observing relay
//! run inside the test future, so cancellation drops both listeners and every stream.
use super::test_support::{BUSY, Reports};
use super::*;
use crate::CompositeScheduledPromptRunner;
use codex_acp_adapter::test_support::native_approval_peer::NativeApprovalPeer;
use codex_native_integration::NativeSchemaBundle;
use futures_util::{SinkExt, StreamExt};
use router_clock::ClockNow as _;
use router_clock::ManualClock;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream, UnixListener, UnixStream},
    process::{Child, Command},
    sync::Notify,
};

const APPROVAL: &str = "item/commandExecution/requestApproval";
const RESOLVED: &str = "serverRequest/resolved";
const GRACE: Duration = Duration::from_secs(60);

struct AlwaysNotOwned;
impl ScheduledPromptTier for AlwaysNotOwned {
    fn try_execute<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: &'a dyn ScheduledPromptOutcomes,
    ) -> BoxFuture<'a, ScheduledPromptTierOutcome> {
        Box::pin(std::future::ready(ScheduledPromptTierOutcome::NotOwned))
    }
}

#[derive(Default)]
struct Mock {
    held: Notify,
    release: Notify,
}

impl Mock {
    async fn serve(&self, listener: TcpListener) {
        let mut index = 0;
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            let mut request = String::new();
            stream.read_line(&mut request).await.unwrap();
            let mut length = 0;
            loop {
                let mut line = String::new();
                assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(size) = line.to_lowercase().strip_prefix("content-length:") {
                    length = size.trim().parse().unwrap();
                }
            }
            assert!(length <= 16 * 1024 * 1024, "unexpected fixture body size");
            let mut body = vec![0; length];
            stream.read_exact(&mut body).await.unwrap();
            let mut socket = stream.into_inner();
            if !request.starts_with("POST /v1/responses ") {
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").await.unwrap();
                socket.flush().await.unwrap();
                let _ = socket.shutdown().await;
                continue;
            }
            index += 1;
            let payload: Value = serde_json::from_slice(&body).unwrap();
            let script = "bootstrap schedule-a schedule-b held-c approval-d function_call_output approval-e1 function_call_output approval-e2 function_call_output held-f";
            let expected = script.split_whitespace().nth(index - 1).unwrap();
            assert!(
                payload["input"].to_string().contains(expected),
                "wrong prompt for request {index}"
            );
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").await.unwrap();
            let id = format!("resp_fixture_{index}");
            let response = json!({"id":id,"status":"in_progress","output":[]});
            let created = json!({"type":"response.created","response":response});
            event(&mut socket, created).await;
            if matches!(index, 4 | 8 | 11) {
                self.held.notify_one();
                self.release.notified().await;
            }
            let item = if matches!(index, 5 | 7 | 9) {
                let args = json!({"cmd":"echo fixture-approval","login":false,
                    "sandbox_permissions":"require_escalated","justification":"Exercise fixture approval"});
                json!({"type":"function_call","name":"exec_command","call_id":format!("call_{index}"),"arguments":args.to_string()})
            } else {
                json!({"type":"message","role":"assistant","id":format!("msg_{index}"),"status":"completed",
                       "content":[{"type":"output_text","text":format!("fixture-{index}")}]})
            };
            let done = json!({"type":"response.output_item.done","output_index":0,"item":item});
            event(&mut socket, done).await;
            let result = json!({"id":id,"status":"completed","output":[item],
                "usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}});
            let completed = json!({"type":"response.completed","response":result});
            event(&mut socket, completed).await;
            socket.flush().await.unwrap();
            let _ = socket.shutdown().await;
        }
    }
}

async fn event(socket: &mut TcpStream, data: Value) {
    let name = data["type"].as_str().unwrap();
    socket
        .write_all(format!("event: {name}\ndata: {data}\n\n").as_bytes())
        .await
        .unwrap();
}

struct Fixture {
    root: PathBuf,
    executable: PathBuf,
    schemas: Arc<NativePayloadSchemas>,
    mock: Mock,
}

fn isolated_command(executable: &Path, root: &Path) -> Command {
    let mut cmd = Command::new(executable);
    cmd.env_clear()
        .env("PATH", env::var_os("PATH").unwrap())
        .env("HOME", root)
        .env("CODEX_HOME", root.join("codex_home"))
        .env("CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED", "1")
        .current_dir(root.join("work"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true);
    cmd
}

impl Fixture {
    async fn new(root: PathBuf, listener: &TcpListener) -> Self {
        let executable = env::split_paths(&env::var_os("PATH").expect("codex requires PATH"))
            .map(|dir| dir.join("codex"))
            .find(|path| path.is_file())
            .expect("install codex on PATH to run the native schedule journey");
        let home = root.join("codex_home");
        let work = root.join("work");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&work).unwrap();
        let address = listener.local_addr().unwrap();
        let config = format!(
            r#"
model = "gpt-5.4"
model_reasoning_effort = "medium"
approval_policy = "on-request"
sandbox_mode = "workspace-write"
model_provider = "mock_sse"
[model_providers.mock_sse]
name = "Loopback fixture"
base_url = "http://{address}/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
[projects.{work:?}]
trust_level = "trusted"
"#
        );
        fs::write(home.join("config.toml"), config).unwrap();
        let export = root.join("schemas");
        fs::create_dir(&export).unwrap();
        let mut command = isolated_command(&executable, &root);
        command.args(["app-server", "generate-json-schema"]);
        command.args(["--experimental", "--out"]).arg(&export);
        assert!(command.status().await.expect("run codex on PATH").success());
        let bundle = NativeSchemaBundle::from_export_directory(&export).unwrap();
        let schemas = Arc::new(NativePayloadSchemas::from_bundle(&bundle).unwrap());
        assert!(schemas.supports_server_messages());
        Self {
            root,
            executable,
            schemas,
            mock: Mock::default(),
        }
    }

    async fn launch(&self, index: u32) -> (Child, Connection, App) {
        let path = self.root.join(format!("app{index}.sock"));
        let mut child = isolated_command(&self.executable, &self.root)
            .args(["app-server", "--listen"])
            .arg(format!("unix://{}", path.display()))
            .spawn()
            .expect("launch isolated Codex");
        let control = loop {
            assert!(
                child.try_wait().unwrap().is_none(),
                "Codex exited before initialization"
            );
            if path.exists()
                && let Ok(client) = Connection::connect(&path).await
            {
                break client;
            }
            tokio::task::yield_now().await;
        };
        let proxy = self.root.join(format!("tap{index}.sock"));
        let listener = UnixListener::bind(&proxy).unwrap();
        let home = self.root.join("codex_home");
        let backend = test_support::backend(home, proxy, self.schemas.clone());
        let clock = Arc::new(ManualClock::new("2030-01-01T10:00:00Z".parse().unwrap()));
        let app = App {
            path,
            listener,
            backend,
            clock,
        };
        (child, control, app)
    }
}

struct App {
    path: PathBuf,
    listener: UnixListener,
    backend: NativeControlBackend,
    clock: Arc<ManualClock>,
}

#[derive(Default)]
struct Trace {
    sent: Vec<Value>,
    received: Vec<Value>,
}

impl Trace {
    async fn relay(&mut self, app: &App) {
        let (stream, _) = app.listener.accept().await.unwrap();
        let mut runner = tokio_tungstenite::accept_async(stream).await.unwrap();
        let upstream = UnixStream::connect(&app.path).await.unwrap();
        let (mut codex, _) = tokio_tungstenite::client_async("ws://localhost/", upstream)
            .await
            .unwrap();
        loop {
            let (from_runner, frame) = tokio::select! {
                frame = runner.next() => (true,frame),
                frame = codex.next() => (false,frame),
            };
            let frame = frame.expect("premature close").expect("native carrier");
            if frame.is_text() {
                let message: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
                if from_runner {
                    if message.get("result").is_some() || message.get("error").is_some() {
                        assert!(
                            !self.received.iter().any(|m| m["method"] == RESOLVED),
                            "approval already resolved before reply"
                        );
                    }
                    self.sent.push(message);
                } else {
                    self.received.push(message);
                }
            }
            if from_runner {
                codex.send(frame).await.unwrap();
            } else {
                runner.send(frame).await.unwrap();
            }
        }
    }

    fn incoming(&self, method: &str, id: &str) -> &Value {
        self.received
            .iter()
            .find(|msg| msg["method"] == method && msg["params"]["threadId"] == id)
            .unwrap_or_else(|| panic!("missing {method} for scheduled thread"))
    }

    fn check_error(&self, id: &str, reason: &str) {
        let request = self.incoming(APPROVAL, id);
        assert!(request["params"]["turnId"].is_string() && !request["id"].is_null());
        let expected = json!({"id":request["id"],"error":{"code":-32000,"message":reason}});
        assert_eq!(
            self.sent
                .iter()
                .filter(|msg| msg["id"] == request["id"])
                .collect::<Vec<_>>(),
            vec![&expected]
        );
        assert!(
            !self
                .sent
                .iter()
                .any(|msg| msg["method"] == "turn/interrupt")
        );
    }
}

impl App {
    fn native(&self) -> NativeScheduledPromptRunner {
        NativeScheduledPromptRunner::new(self.backend.clone(), Arc::default(), self.clock.clone())
    }

    async fn trace(&self, run: impl Future) -> Trace {
        let mut trace = Trace::default();
        tokio::select! {
            biased;
            _ = run => {}
            () = trace.relay(self) => panic!("relay ended early"),
        }
        trace
    }

    async fn busy(&self, native: &NativeScheduledPromptRunner, id: &str) {
        let reports = Reports::default();
        let trace = self.trace(native.try_execute(id, "busy", &reports)).await;
        reports.check(0, &[BUSY]);
        let read = trace
            .sent
            .iter()
            .find(|m| m["method"] == "thread/read")
            .expect("lease still held");
        assert_eq!(read["params"]["threadId"], id);
        assert!(!trace.sent.iter().any(|msg| msg["method"] == "turn/start"));
    }
}

async fn read(client: &mut Connection, id: &str) -> Value {
    let reply = client
        .request("thread/read", json!({"threadId":id,"includeTurns":true}))
        .await
        .unwrap();
    assert_eq!(reply["thread"]["id"], id);
    reply["thread"].clone()
}

async fn settled(client: &mut Connection, id: &str, status: &str, turn: &Value) {
    assert!(turn.is_string());
    loop {
        let thread = read(client, id).await;
        let last = thread["turns"].as_array().unwrap().last().unwrap();
        if thread["status"]["type"] == "idle" && last["status"] != "inProgress" {
            assert_eq!(last["id"], *turn);
            assert_eq!(last["status"], status);
            return;
        }
        tokio::task::yield_now().await;
        assert_eq!(thread["status"]["type"], "active");
    }
}

fn settings(reply: &Value) -> Value {
    json!({"cwd":reply["cwd"],"model":reply["model"],"approvalPolicy":reply["approvalPolicy"],
           "sandbox":reply["sandbox"],"reasoningEffort":reply["reasoningEffort"]})
}

async fn notification(client: &mut Connection, id: &str, method: &str) -> Value {
    loop {
        let msg = client.next_message().await.unwrap();
        if msg["method"] == method && msg["params"]["threadId"] == id {
            return msg;
        }
    }
}

fn accepted(clock: &ManualClock) -> Outcome {
    Outcome::TurnAccepted {
        accepted_at: clock.utc_now(),
    }
}

impl Fixture {
    async fn exercise(&self) {
        let (mut child, mut client, app) = self.launch(1).await;
        let created = client
            .request("thread/start", json!({"cwd":self.root.join("work")}))
            .await
            .unwrap();
        let id = created["thread"]["id"].as_str().unwrap();
        let original = settings(&created);
        assert_eq!(original["cwd"], json!(self.root.join("work")));
        assert_eq!(original["model"], "gpt-5.4");
        assert_eq!(original["approvalPolicy"], "on-request");
        assert_eq!(original["sandbox"]["type"], "workspaceWrite");
        assert_eq!(original["reasoningEffort"], "medium");
        let text = |value: &str| json!({"threadId":id,"input":[{"type":"text","text":value}]});
        let prompt = text("bootstrap");
        let bootstrap = client.request("turn/start", prompt).await.unwrap();
        let done = notification(&mut client, id, "turn/completed").await;
        assert_eq!(done["params"]["turn"]["id"], bootstrap["turn"]["id"]);
        settled(&mut client, id, "completed", &bootstrap["turn"]["id"]).await;

        let composite = CompositeScheduledPromptRunner::new(vec![
            Box::new(AlwaysNotOwned),
            Box::new(app.native()),
        ]);
        let reports = Reports::default();
        let trace = app
            .trace(composite.execute(id, "schedule-a", &reports))
            .await;
        reports.check(1, &[accepted(&app.clock), Outcome::TurnFinished {}]);
        let raw = trace.incoming("turn/completed", id);
        assert!(raw.get("id").is_none());
        assert_eq!(raw["params"]["turn"]["status"], "completed");
        drop(client);
        child.kill().await.unwrap();
        eprintln!("(a) loaded composite completed with an absent or null notification ID");

        let (mut child, mut client, app) = self.launch(2).await;
        assert_eq!(read(&mut client, id).await["status"]["type"], "notLoaded");
        let native = app.native();
        let reports = Reports::default();
        let run = native.try_execute(id, "schedule-b", &reports);
        let trace = app.trace(run).await;
        let resume = trace
            .sent
            .iter()
            .find(|m| m["method"] == "thread/resume")
            .unwrap();
        assert_eq!(resume["params"], json!({"threadId":id}));
        reports.check(1, &[accepted(&app.clock), Outcome::TurnFinished {}]);
        let resumed = client
            .request("thread/resume", json!({"threadId":id}))
            .await
            .unwrap();
        assert_eq!(settings(&resumed), original);
        eprintln!("(b) persisted thread resumed with original settings");

        let held = client.request("turn/start", text("held-c")).await.unwrap();
        self.mock.held.notified().await;
        assert_eq!(read(&mut client, id).await["status"]["type"], "active");
        app.busy(&native, id).await;
        self.mock.release.notify_one();
        let done = notification(&mut client, id, "turn/completed").await;
        assert_eq!(done["params"]["turn"]["id"], held["turn"]["id"]);
        assert_eq!(done["params"]["turn"]["status"], "completed");
        settled(&mut client, id, "completed", &held["turn"]["id"]).await;
        drop(client);
        child.kill().await.unwrap();
        eprintln!("(c) active turn refused before submission");

        let (mut child, mut client, app) = self.launch(3).await;
        assert_eq!(read(&mut client, id).await["status"]["type"], "notLoaded");
        drop(client);
        let native = app.native();
        let reports = Reports::default();
        let deadline = ClockInstant::ZERO.after(GRACE);
        let trace = tokio::select! {
            trace = app.trace(native.try_execute(id, "approval-d", &reports)) => trace,
            () = app.clock.not_due_check_now(deadline) => panic!("unexpected approval grace"),
        };
        let waits = app.clock.wait_registrations_since(0);
        assert!(waits.iter().all(|wait| wait.deadline != deadline));
        reports.check(1, &[accepted(&app.clock), Outcome::TurnFinished {}]);
        trace.check_error(id, "Approval turn is not bound");
        let mut client = Connection::connect(&app.path).await.unwrap();
        let turn = &trace.incoming(APPROVAL, id)["params"]["turnId"];
        settled(&mut client, id, "completed", turn).await;
        eprintln!("(d) unregistered approval failed alone and Codex continued");

        client
            .request("thread/resume", json!({"threadId":id}))
            .await
            .unwrap();
        let mut peer = NativeApprovalPeer::attach(native.holder.approvals(), app.clock.clone());
        self.attended(&app, &native, id, &mut client, &mut peer)
            .await;
        drop(client);
        let mut checker = Connection::connect(&app.path).await.unwrap();
        assert_eq!(read(&mut checker, id).await["status"]["type"], "idle");
        drop(checker);
        // The manual clock indexes previous checks by deadline and time of observation.
        app.clock.advance(Duration::from_secs(1)).unwrap();
        self.unattended(&app, &native, id, &mut peer).await;
        self.disconnected(&app, &native, id).await;
        child.kill().await.unwrap();
    }

    async fn attended(
        &self,
        app: &App,
        native: &NativeScheduledPromptRunner,
        id: &str,
        client: &mut Connection,
        peer: &mut NativeApprovalPeer,
    ) {
        let reports = Reports::default();
        let interact = async {
            let request = notification(client, id, APPROVAL).await;
            let ask = peer.asks.recv().await.unwrap();
            assert!(
                request["params"]["command"]
                    .as_str()
                    .unwrap()
                    .contains("echo fixture-approval")
            );
            client
                .submit_callback_response(request["id"].clone(), json!({"decision":"accept"}))
                .await
                .unwrap();
            self.mock.held.notified().await;
            assert_eq!(peer.ends.recv().await.unwrap().0, *ask.waiting_request());
            peer.decide(&ask, 1);
            self.mock.release.notify_one();
        };
        let run = native.try_execute(id, "approval-e1", &reports);
        let (trace, ()) = tokio::join!(app.trace(run), interact);
        let request = trace.incoming(APPROVAL, id);
        assert_eq!(
            trace.incoming(RESOLVED, id)["params"]["requestId"],
            request["id"]
        );
        for msg in &trace.sent {
            assert!(
                msg.get("result").is_none()
                    && msg.get("error").is_none()
                    && msg["method"] != "turn/interrupt"
            );
        }
        reports.check(1, &[accepted(&app.clock), Outcome::TurnFinished {}]);
        eprintln!("(e1) second client resolved approval and withdrew the exact wait");
    }

    async fn unattended(
        &self,
        app: &App,
        native: &NativeScheduledPromptRunner,
        id: &str,
        peer: &mut NativeApprovalPeer,
    ) {
        let reports = Reports::default();
        let accepted = accepted(&app.clock);
        let run = native.try_execute(id, "approval-e2", &reports);
        let expire = async {
            let ask = peer.asks.recv().await.unwrap();
            for advance in [59, 1] {
                app.clock.advance(Duration::from_secs(advance)).unwrap();
                reports.check(1, std::slice::from_ref(&accepted));
                assert!(app.clock.active_waits().is_empty());
            }
            peer.expire(&ask);
        };
        let (trace, ()) = tokio::join!(app.trace(run), expire);
        trace.check_error(id, "Approval request timed out");
        let turn = &trace.incoming(APPROVAL, id)["params"]["turnId"];
        reports.check(1, &[accepted, Outcome::TurnFinished {}]);
        let mut client = Connection::connect(&app.path).await.unwrap();
        settled(&mut client, id, "completed", turn).await;
        eprintln!(
            "(e2) approval waited for custody beyond the old deadline and the turn continued"
        );
    }

    async fn disconnected(&self, app: &App, native: &NativeScheduledPromptRunner, id: &str) {
        let reports = Reports::default();
        let until_held = async {
            reports.accepted.notified().await;
            self.mock.held.notified().await;
        };
        let trace = app.trace(async {
            tokio::select! {
                _ = native.try_execute(id,"held-f",&reports) => panic!("turn finished before release"),
                () = until_held => {}
            }
        }).await;
        reports.check(1, &[accepted(&app.clock)]);
        let mut client = Connection::connect(&app.path).await.unwrap();
        let active = read(&mut client, id).await;
        assert_eq!(active["status"]["type"], "active");
        let reply = trace
            .received
            .iter()
            .find(|m| m["result"]["turn"]["id"].is_string())
            .unwrap();
        let turn = &reply["result"]["turn"]["id"];
        assert!(trace.sent.iter().all(|m| m["method"] != "turn/interrupt"));
        app.busy(native, id).await;
        client
            .request("thread/resume", json!({"threadId":id}))
            .await
            .unwrap();
        self.mock.release.notify_one();
        let done = notification(&mut client, id, "turn/completed").await;
        assert_eq!(done["params"]["turn"]["id"], *turn);
        assert_eq!(done["params"]["turn"]["status"], "completed");
        settled(&mut client, id, "completed", turn).await;
        eprintln!("(f) second run reached thread/read, original survived disconnect");
    }
}

#[tokio::test]
#[ignore = "requires installed codex binary on PATH; run with --run-ignored only"]
async fn real_codex_app_server_native_schedule_journey() {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fixture = Fixture::new(root.path().canonicalize().unwrap(), &listener).await;
    tokio::select! {
        () = Box::pin(fixture.exercise()) => {}
        () = fixture.mock.serve(listener) => panic!("model fixture ended early"),
    }
    root.close().unwrap();
}
