//! A chat of the installed Claude Code in a pane of a real Rex hears of a message, before and
//! after a restart of the Host.
//!
//! Real: the shipping collaboration runtime with its credentials store, a Tokio Central, the
//! lifecycle owner's answers on `host.sock`, both compiled command line programs, Rex and Claude.
//! Stand-ins: the owner who approves the chat, the chat that writes the message, and Claude's
//! model. Rex runs as a server of this test, and Claude in an empty home behind a sandbox
//! without the keychain, the network and the Router's own ports. It also may not open its own
//! socket for messages: the Router uses Rex only for a chat without a better way in.
//!
//! Ignored by default: it needs Rex 1.0.2 or later, Claude Code and the built, signed programs.

use router_clock::ClockNow as _;
use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_client::CollaborationClient;
use router_clock::{ManualClock, RuntimeClock, SystemRuntimeClock, timeout};
use serde_json::{Value, json};
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::message_tools::{
    MessageSendOutcome, MessageStatusArguments, MessageToolResult, MessageWriteStatus,
};
use switchboard_rex_delivery::{
    binding_registry::RexChatState,
    domain::{REX_INBOX_NUDGE_TEXT, RexSkipReason},
};

use super::super::CollaborationRuntime;
use super::interactive_admission_startup::{
    CURSOR_CHAT, admit_with_owner_approval, enroll, message, start_runtime,
};
use crate::{HostCoordinationPaths, HostInstance, RexPaneReport};

#[path = "rex_pane_journey_antigravity_test.rs"]
mod antigravity;

const CHAT: &str = "7b1f0c52-3c39-4c0e-9d0c-6f3f0f4b7a10";
/// The model's answer to a prompt with these words waits until the test lets it go.
pub(super) const LONG_TASK: &str = "Take your time.";
pub(super) const PATIENCE: Duration = Duration::from_secs(45);
const WHOLE_JOURNEY: Duration = Duration::from_secs(240);
const REX: &str = "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex";

pub(super) fn built(variable: &str) -> PathBuf {
    let path = std::env::var_os(variable)
        .unwrap_or_else(|| panic!("{variable} must name the built and signed program"));
    PathBuf::from(path).canonicalize().unwrap()
}

/// Answers every prompt with one word and keeps what the chat was told.
async fn start_model(finish: Arc<tokio::sync::Notify>) -> (String, Arc<Mutex<Vec<String>>>) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let kept = heard.clone();
    let answer = move |body: String| {
        let (kept, finish) = (kept.clone(), finish.clone());
        async move {
            let request: Value = serde_json::from_str(&body).unwrap_or_default();
            if request["tools"]
                .as_array()
                .is_some_and(|tools| tools.len() > 3)
            {
                let asked = request["messages"].as_array().and_then(|all| all.last());
                let slow = asked.is_some_and(|asked| asked.to_string().contains(LONG_TASK));
                kept.lock().unwrap().push(body);
                if slow {
                    finish.notified().await;
                }
            }
            let events = [
                json!({"type":"message_start","message":{"id":"m","type":"message","role":"assistant","model":"stand-in","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1}}}),
                json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"heard"}}),
                json!({"type":"content_block_stop","index":0}),
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":1}}),
                json!({"type":"message_stop"}),
            ];
            let stream: String = events
                .iter()
                .map(|event| {
                    let kind = event["type"].as_str().unwrap();
                    format!("event: {kind}\ndata: {event}\n\n")
                })
                .collect();
            ([("content-type", "text/event-stream")], stream)
        }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let routes = axum::Router::new().fallback(answer);
    tokio::spawn(async move { axum::serve(listener, routes).await });
    (address, heard)
}

/// The test's own Rex server and the one pane in it.
pub(super) struct ChatInRex {
    pub(super) folder: tempfile::TempDir,
    _server: tokio::process::Child,
    pub(super) session: String,
    pub(super) block: String,
    pub(super) clock: SystemRuntimeClock,
}
impl ChatInRex {
    pub(super) async fn start_server() -> Self {
        // Short enough for a socket, private, and without links on its way.
        let folder = tempfile::Builder::new()
            .prefix("")
            .rand_bytes(4)
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(std::env::temp_dir().canonicalize().unwrap())
            .unwrap();
        let home = folder.path();
        let work = home.join("work");
        std::fs::create_dir(&work).unwrap();
        std::fs::write(home.join("init.lua"), "").unwrap();
        let owner = std::env::home_dir().unwrap();
        std::fs::write(home.join("guard.sb"), sandbox(&owner)).unwrap();
        let server = tokio::process::Command::new(owner.join(REX))
            .args(["server", "run", "--listen"])
            .arg(format!("unix://{}/s", home.display()))
            .arg("--state-dir")
            .arg(home.join("state"))
            .args(["--restore=false", "--no-fs", "--config"])
            .arg(home.join("init.lua"))
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let chat = Self {
            folder,
            _server: server,
            session: String::new(),
            block: String::new(),
            clock: SystemRuntimeClock::new(),
        };
        chat.until("Rex answers", async |chat| {
            chat.rex(&["server", "status", "--json"]).await.is_some()
        })
        .await;
        chat
    }
    /// Opens the pane with `program`, which finds its chat's Router through its environment.
    pub(super) async fn open(
        &mut self,
        router_root: &Path,
        environment: &[(&str, &str)],
        program: &[&str],
    ) {
        let home = self.folder.path().to_owned();
        let mut open: Vec<String> = ["new", "chat", "--shell=none", "--json", "-c"]
            .map(str::to_owned)
            .to_vec();
        open.push(home.join("work").display().to_string());
        let (home, router_root) = (
            home.display().to_string(),
            router_root.display().to_string(),
        );
        let rex = format!("unix://{home}/s");
        let shared = [
            ("HOME", home.as_str()),
            ("REX_SERVER", rex.as_str()),
            ("CODEX_ROUTER_DEBUG_ROUTER_ROOT", router_root.as_str()),
        ];
        for (name, value) in shared.iter().chain(environment) {
            open.extend(["--env".to_owned(), format!("{name}={value}")]);
        }
        let guard = format!("{home}/guard.sb");
        open.extend(["--", "/usr/bin/sandbox-exec", "-f", &guard].map(str::to_owned));
        open.extend(program.iter().map(|&part| part.to_owned()));
        let open: Vec<_> = open.iter().map(String::as_str).collect();
        let opened = self.rex(&open).await.unwrap();
        self.session = opened["session_id"].as_str().unwrap().to_owned();
        self.block = opened["initial_windows"][0]["block_ids"][0]
            .as_str()
            .unwrap()
            .to_owned();
    }
    async fn open_claude(model: &str, router_root: &Path) -> Self {
        let mut chat = Self::start_server().await;
        let work = chat.folder.path().join("work");
        let settings = json!({
            "hasCompletedOnboarding": true,
            "theme": "dark",
            "customApiKeyResponses": {"approved": ["de-up-key-0000000000"], "rejected": []},
            "projects": {work.to_str().unwrap(): {"hasTrustDialogAccepted": true}},
        });
        std::fs::write(
            chat.folder.path().join(".claude.json"),
            settings.to_string(),
        )
        .unwrap();
        let claude = std::env::home_dir().unwrap().join(".local/bin/claude");
        let environment = [
            ("ANTHROPIC_BASE_URL", model),
            ("ANTHROPIC_API_KEY", "sk-ant-made-up-key-0000000000"),
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
            ("DISABLE_AUTOUPDATER", "1"),
        ];
        let claude = [claude.to_str().unwrap(), "--session-id", CHAT];
        chat.open(router_root, &environment, &claude).await;
        // Here the Host looks for Claude's own session files.
        std::os::unix::fs::symlink(
            chat.folder.path().join(".claude/sessions"),
            router_root.join("peers"),
        )
        .unwrap();
        chat.until("Claude shows its input line", async |chat| {
            chat.screen().await.contains('❯')
        })
        .await;
        chat
    }
    pub(super) async fn rex(&self, arguments: &[&str]) -> Option<Value> {
        let output = tokio::process::Command::new(std::env::home_dir().unwrap().join(REX))
            .args(["--autostart=false", "-S"])
            .arg(format!("unix://{}/s", self.folder.path().display()))
            .args(arguments)
            .env_clear()
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = timeout(&self.clock, PATIENCE, output)
            .await
            .unwrap()
            .unwrap();
        output
            .status
            .success()
            .then(|| serde_json::from_slice(&output.stdout).unwrap_or(Value::Null))
    }
    pub(super) async fn until(&self, what: &str, mut done: impl AsyncFnMut(&Self) -> bool) {
        now_waiting(what);
        let waited = timeout(&self.clock, PATIENCE, async {
            while !done(self).await {
                self.clock.sleep_for(Duration::from_millis(100)).await;
            }
        });
        if waited.await.is_err() {
            panic!("waited in vain until {what}:\n{}", self.screen().await);
        }
    }
    pub(super) async fn call(&self, method: &str, payload: Value) -> Value {
        let payload = payload.to_string();
        self.rex(&["block", "call", "-b", &self.block, method, &payload])
            .await
            .unwrap()
    }
    pub(super) async fn screen(&self) -> String {
        let text = self
            .call("format", json!({"format": "text", "trim": true}))
            .await;
        text["content"].as_str().unwrap().to_owned()
    }
    /// What the program itself says to Rex.
    pub(super) async fn status(&self) -> String {
        let status = self.call("program_status", json!({})).await;
        let state = status["records"][0]["state"].as_str();
        state.unwrap_or_default().to_owned()
    }
    /// The chat runs one command itself, as its owner does with `!`.
    async fn run(&self, command: &str) -> String {
        let answer = self.folder.path().join("answer");
        let _absent = std::fs::remove_file(&answer);
        let line = format!(
            "{command} > {0}.part 2>&1; mv {0}.part {0}",
            answer.display()
        );
        self.call("input", json!({"parts": [{"text": "!"}]})).await;
        self.until("Claude expects a command", async |chat| {
            chat.screen().await.contains("! for shell mode")
        })
        .await;
        self.call(
            "input",
            json!({"parts": [{"paste": line}, {"key": "enter"}]}),
        )
        .await;
        self.until("the chat's command is done", async |_| answer.exists())
            .await;
        std::fs::read_to_string(answer).unwrap()
    }
}
fn sandbox(owner: &Path) -> String {
    let owner = owner.display();
    let mut rules = format!(
        r#"(version 1)
(allow default)
(deny mach-lookup (global-name-prefix "com.apple.security"))
(deny mach-lookup (global-name "com.apple.SecurityServer"))
(deny file-read* file-write* (subpath "{owner}/Library/Keychains") (subpath "{owner}/.claude") (subpath "{owner}/.codex") (subpath "{owner}/.codex-router") (subpath "{owner}/.gemini") (subpath "{owner}/.config"))
(deny file-write* (subpath "{owner}"))
(deny file-write* (subpath "/private/tmp/cc-socks"))
(deny network-outbound (remote ip))
(allow network-outbound (remote ip "localhost:*"))
(deny network-outbound (subpath "{owner}/Library/Application Support/rex"))
"#
    );
    for port in 19741..=19743 {
        rules.push_str(&format!(
            "(deny network-outbound (remote ip \"localhost:{port}\"))\n"
        ));
    }
    rules
}

static WAITS_FOR: Mutex<String> = Mutex::new(String::new());
/// Said when the whole test takes too long.
pub(super) fn now_waiting(what: &str) {
    what.clone_into(&mut WAITS_FOR.lock().unwrap());
}
/// No journey may hang: every wait in it lies within this limit.
pub(super) async fn within_the_limit(journey: impl Future<Output = ()>) {
    if timeout(&SystemRuntimeClock::new(), WHOLE_JOURNEY, journey)
        .await
        .is_err()
    {
        let what = WAITS_FOR.lock().unwrap();
        panic!("not done within {WHOLE_JOURNEY:?}; it waited until {what}");
    }
}
/// After a start the Host first has to reach Central. Its pauses run on its own clock; a try to
/// connect gets real time.
pub(super) async fn until_connected(runtime: &CollaborationRuntime, clock: &ManualClock) {
    now_waiting("the Host has reached Central");
    let real = SystemRuntimeClock::new();
    let connected = || {
        let status = runtime.message_status().map(|seen| seen.status);
        status == Some(switchboard_message_system::MessageSystemStatus::Connected)
    };
    loop {
        for _ in 0..50 {
            if connected() {
                return;
            }
            real.sleep_for(Duration::from_millis(100)).await;
        }
        clock.advance(Duration::from_secs(5)).unwrap();
    }
}
/// Ends one run of the Host. Its parts get their time to stop from the Host's own clock, so that
/// clock goes on meanwhile.
pub(super) async fn stop_host(runtime: CollaborationRuntime, clock: &ManualClock) {
    now_waiting("the Host has stopped");
    let real = SystemRuntimeClock::new();
    let mut stopping = std::pin::pin!(runtime.shutdown());
    let mut seconds = 0;
    loop {
        tokio::select! {
            biased;
            stopped = &mut stopping => break stopped.unwrap(),
            () = real.sleep_for(Duration::from_millis(500)) => {
                clock.advance(Duration::from_secs(1)).unwrap();
                seconds += 1;
            }
        }
    }
    eprintln!("the Host stopped after {seconds} s of its own time");
}

/// Answers `host.sock` for as long as it lives, as the running Host does.
pub(super) fn serve_operator(
    root: &Path,
    runtime: &CollaborationRuntime,
) -> tokio::task::JoinHandle<()> {
    let instance = HostInstance::acquire(HostCoordinationPaths::for_router_root(root)).unwrap();
    let (root, admission) = (root.to_owned(), runtime.interactive_session_admission());
    let rex = runtime.rex_binding.clone();
    tokio::spawn(async move {
        loop {
            crate::lifecycle_owner::operator_exchange_test_support::serve_one_operator_exchange_with_rex(
                &instance,
                &root,
                admission.clone(),
                rex.clone(),
            )
            .await;
        }
    })
}

/// What `codex-router doctor` asks the Host.
async fn list_panes(root: &Path) -> crate::RexPanesReport {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let paths = HostCoordinationPaths::for_router_root(root);
    let mut stream = tokio::net::UnixStream::connect(paths.operator_socket())
        .await
        .unwrap();
    let request = crate::encode_operator_request(&crate::OperatorRequest::RexPanes).unwrap();
    stream.write_all(&request).await.unwrap();
    stream.shutdown().await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    let crate::OperatorFrame::Terminal(answer) = crate::decode_operator_frame(&answer).unwrap()
    else {
        panic!("no answer")
    };
    answer.rex_panes().unwrap().clone()
}

/// How often our line stands in the last request to the model.
fn times_told(heard: &Mutex<Vec<String>>) -> usize {
    let heard = heard.lock().unwrap();
    heard
        .last()
        .map_or(0, |body| body.matches(REX_INBOX_NUDGE_TEXT).count())
}

/// The other chat, which writes to the one in the pane.
pub(super) struct Writer<'a> {
    pub(super) root: &'a Path,
    pub(super) token_file: &'a Path,
    pub(super) machine: &'a workspace_ids::MachineId,
    pub(super) clock: &'a Arc<ManualClock>,
    pub(super) to: &'a str,
}
impl Writer<'_> {
    /// It writes, and the Host's own time goes on until the line stands in the pane.
    pub(super) async fn write_and_wait(
        &self,
        body: &str,
        runtime: &CollaborationRuntime,
        chat: &ChatInRex,
        heard: &Mutex<Vec<String>>,
    ) {
        let before = times_told(heard);
        now_waiting("our line stands in the pane");
        self.write(body).await;
        self.until_told(before, runtime, chat, heard).await;
    }
    /// The chat works on a long task. Nothing is typed before its turn has ended.
    pub(super) async fn write_to_a_working_chat(
        &self,
        body: &str,
        runtime: &CollaborationRuntime,
        chat: &ChatInRex,
        heard: &Mutex<Vec<String>>,
        finish: &tokio::sync::Notify,
    ) {
        let before = times_told(heard);
        chat.until("the chat works", async |chat| {
            chat.status().await == "working"
        })
        .await;
        self.write(body).await;
        let last_outcome = || {
            let rex = runtime.rex_binding.as_ref().unwrap();
            let chats = rex.registrar.services.registry.report();
            chats[0].1.last_try.map(|last| last.outcome)
        };
        // Each step is a minute of the Host, and gives Rex and `ps` a moment of real time.
        chat.until("the Router has looked at the working chat", async |chat| {
            self.clock.advance(Duration::from_secs(60)).unwrap();
            chat.clock.sleep_for(Duration::from_secs(2)).await;
            last_outcome() == Some(RexSkipReason::ProgramWorking.into())
        })
        .await;
        assert_eq!(times_told(heard), before);
        assert_eq!(chat.status().await, "working");
        finish.notify_one();
        chat.until("the turn has ended", async |chat| {
            chat.status().await == "done"
        })
        .await;
        self.until_told(before, runtime, chat, heard).await;
    }
    /// The owner looks at the pane: the line comes when it has rested for five seconds of the
    /// Host's time, and not before.
    pub(super) async fn write_to_a_watched_chat(
        &self,
        body: &str,
        runtime: &CollaborationRuntime,
        chat: &ChatInRex,
        heard: &Mutex<Vec<String>>,
    ) {
        let before = times_told(heard);
        self.write(body).await;
        // Mail is offered at a minute of the Host. Rex and the system then need real time.
        chat.until("the Router waits for a quiet moment", async |chat| {
            self.clock.advance(Duration::from_secs(60)).unwrap();
            let quiet = self.clock.monotonic_now().after(Duration::from_secs(5));
            for _ in 0..30 {
                chat.clock.sleep_for(Duration::from_millis(100)).await;
                if self.clock.has_not_due_check_now(quiet) {
                    return true;
                }
            }
            false
        })
        .await;
        self.clock.advance(Duration::from_secs(4)).unwrap();
        // Only time can show that nothing comes. A line reaches the model within half of it.
        chat.clock.sleep_for(Duration::from_secs(3)).await;
        assert_eq!(times_told(heard), before, "typed before the pane was quiet");
        self.clock.advance(Duration::from_secs(1)).unwrap();
        self.until_told(before, runtime, chat, heard).await;
    }
    /// Writes until Central has the message. The Host's clock moves only between two calls, because
    /// their limits run on it, and each call gets real time: after a start the Host first has to
    /// reach Central.
    async fn write(&self, body: &str) {
        now_waiting("Central has the message");
        let (clock, real) = (self.clock, SystemRuntimeClock::new());
        let writer = CollaborationClient::connect_fixture(self.root, "writing-chat", clock.clone())
            .await
            .unwrap()
            .with_fixture_bearer_token(std::fs::read_to_string(self.token_file).unwrap());
        let mut letter = message(CURSOR_CHAT, self.to, self.machine);
        letter.body = body.to_owned().try_into().unwrap();
        let sent = writer.message_send(letter).await.unwrap();
        let MessageToolResult::Returned(MessageSendOutcome::InOutbox {
            request_id,
            flush_at,
        }) = sent
        else {
            panic!("{sent:?}");
        };
        let wait = flush_at.signed_duration_since(clock.utc_now());
        clock.advance(wait.to_std().unwrap_or_default()).unwrap();
        // The Host sends within three seconds before or after a minute (`flush_marks.rs`), at a
        // moment that differs for each machine and minute. The clock must stand still at the end
        // of that window, not only on the minute, or it jumps over the moment.
        for step in [2_999, 57_001].into_iter().cycle() {
            for _ in 0..30 {
                let status = MessageStatusArguments {
                    caller_session_id: Some(CURSOR_CHAT.parse().unwrap()),
                    request_id: request_id.clone(),
                };
                match writer.message_status(status).await.unwrap() {
                    MessageToolResult::Returned(MessageWriteStatus::Answered { .. }) => return,
                    MessageToolResult::Returned(
                        MessageWriteStatus::InOutbox { .. } | MessageWriteStatus::InFlight,
                    ) => real.sleep_for(Duration::from_millis(50)).await,
                    other => panic!("{other:?}"),
                }
            }
            clock.advance(Duration::from_millis(step)).unwrap();
        }
    }
    async fn until_told(
        &self,
        before: usize,
        runtime: &CollaborationRuntime,
        chat: &ChatInRex,
        heard: &Mutex<Vec<String>>,
    ) {
        // Mail is offered at each minute of the Host's time. Rex, the chat and the processes
        // between them need real time; the Host's time stands still meanwhile, or the limit of a
        // running call to Rex would pass.
        for _ in 0..5 {
            for _ in 0..50 {
                chat.clock.sleep_for(Duration::from_millis(100)).await;
                let told = times_told(heard);
                if told > before {
                    assert_eq!(told, before + 1);
                    return;
                }
            }
            self.clock.advance(Duration::from_secs(60)).unwrap();
        }
        let rex = runtime.rex_binding.as_ref().unwrap();
        panic!(
            "no line reached the chat:\n{}\n{:?}",
            chat.screen().await,
            rex.registrar.services.registry.report()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs Rex 1.0.2, Claude Code, and CODEX_ROUTER_BINARY and AGENT_COLLABORATION_BINARY naming the built programs, signed with scripts/cargo_debug_signing_runner.sh --sign-only"]
async fn a_chat_in_rex_hears_of_a_message_before_and_after_a_host_restart() {
    within_the_limit(claude_journey()).await;
}
async fn claude_journey() {
    let router = built("CODEX_ROUTER_BINARY");
    let collaboration = built("AGENT_COLLABORATION_BINARY");
    let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    central.seat_owner_for_session_approvals().await.unwrap();
    let parent = collaboration_central_tokio::test_support::socket_root().unwrap();
    let enrolled = Arc::new(enroll(&central, parent.path(), clock.clone()).await);
    let root = enrolled.root().to_owned();
    let machine = enrolled.address.machine_id.clone();
    std::fs::write(
        root.join("settings.jsonc"),
        r#"{"rex_fallback":{"enabled":true}}"#,
    )
    .unwrap();
    let link = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let runtime = start_runtime(&root, &enrolled, &link, clock.clone()).await;
    until_connected(&runtime, &clock).await;
    admit_with_owner_approval(&central, &root, &runtime, CHAT, "claude").await;
    let writer = admit_with_owner_approval(&central, &root, &runtime, CURSOR_CHAT, "cursor").await;
    let finish = Arc::new(tokio::sync::Notify::new());
    let (model, heard) = start_model(finish.clone()).await;
    let chat = ChatInRex::open_claude(&model, &root).await;
    let writer = Writer {
        root: &root,
        token_file: Path::new(&writer.token_file_path),
        machine: &machine,
        clock: &clock,
        to: CHAT,
    };
    let panes = |runtime: &CollaborationRuntime| {
        let rex = runtime.rex_binding.as_ref().unwrap();
        rex.registrar.services.registry.report()
    };

    // Any command of the chat binds its pane, although this one finds no service here.
    let operator = serve_operator(&root, &runtime);
    assert!(panes(&runtime).is_empty());
    let mut record =
        vec!["# A chat of the installed Claude Code in a pane of a real Rex\n".to_owned()];
    let shown = async |title: &str| format!("## {title}\n```\n{}\n```\n", chat.screen().await);
    chat.run(&format!("{} whoami", collaboration.display()))
        .await;
    chat.until("the pane is asked for", async |_| {
        !panes(&runtime).is_empty()
    })
    .await;
    let asked = panes(&runtime);
    assert!(
        matches!(asked.as_slice(), [(_, chat)] if matches!(chat.state, RexChatState::Bound(_))),
        "{asked:?}"
    );
    writer
        .write_and_wait("the first message", &runtime, &chat, &heard)
        .await;

    record.push(shown("after the first message").await);

    chat.call(
        "input",
        json!({"parts": [{"paste": LONG_TASK}, {"key": "enter"}]}),
    )
    .await;
    writer
        .write_to_a_working_chat("while it works", &runtime, &chat, &heard, &finish)
        .await;
    record.push(shown("after a message that waited for the end of a turn").await);
    chat.until("the chat rests", async |chat| chat.status().await == "done")
        .await;

    // Another run of the Host. The chat does nothing.
    operator.abort();
    let _aborted = operator.await;
    stop_host(runtime, &clock).await;
    let runtime = start_runtime(&root, &enrolled, &link, clock.clone()).await;
    until_connected(&runtime, &clock).await;
    writer
        .write_and_wait("the second message", &runtime, &chat, &heard)
        .await;

    record.push(shown("after a restart of the Host and the second message").await);
    let last = heard.lock().unwrap().last().unwrap().clone();
    let prompts = last.matches(REX_INBOX_NUDGE_TEXT).count();
    record.push(format!(
        "## the model's last request holds our line {prompts} times\n"
    ));

    // The chat asks for itself, and everybody can read the state.
    let operator = serve_operator(&root, &runtime);
    let printed = chat
        .run(&format!(
            "{} session admit --json --router-root {}",
            router.display(),
            root.display()
        ))
        .await;
    let admitted: Value =
        serde_json::from_str(printed.trim()).unwrap_or_else(|_| panic!("{printed}"));
    assert_eq!(admitted["rex_bound"], true, "{printed}");
    let listed = list_panes(&root).await;
    assert!(listed.enabled);
    let [listed] = listed.chats.as_slice() else {
        panic!("{listed:?}")
    };
    assert_eq!(
        (listed.session_id.as_str(), &listed.pane),
        (CHAT, &RexPaneReport::Bound)
    );
    let last_try = listed.last_try.as_ref().unwrap();
    assert_eq!(last_try.outcome, "the line was sent");
    record.push(format!("## the Host's list of chats in Rex\n{listed:?}\n"));
    record.push(format!(
        "## what `session admit` printed in the chat\n{printed}"
    ));
    if let Some(file) = std::env::var_os("REX_TEST_RECORD") {
        std::fs::write(file, record.join("\n")).unwrap();
    }
    operator.abort();
    let _aborted = operator.await;
    stop_host(runtime, &clock).await;
    central.close().await.unwrap();
}
