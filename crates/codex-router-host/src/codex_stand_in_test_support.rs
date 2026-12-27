//! A stand-in for the installed `codex`, so that a test's servers are real processes with a
//! real socket, signals and environment. Its executable starts this test program again, which
//! reports to the test and does what the test says, and nothing on its own.
use futures_util::{SinkExt, StreamExt};
use router_clock::{ManualClock, RuntimeClock as _};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    process::exit,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, Lines},
    net::{
        UnixListener, UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    signal::unix::{SignalKind, signal},
    sync::{broadcast, mpsc},
};
use tokio_tungstenite::{accept_async, tungstenite::Message};

const CONTROL: &str = "CODEX_STAND_IN_CONTROL";
const ENDPOINT: &str = "CODEX_STAND_IN_ENDPOINT";
/// Variables of the Host that would send an account's sessions elsewhere. A server reports
/// which it has. It always has a folder of its own.
pub(crate) fn foreign_names() -> impl Iterator<Item = &'static str> {
    let names = codex_account_adapter::CONFLICTING_ENVIRONMENT.into_iter();
    names.filter(|name| *name != "CODEX_HOME")
}

/// What a server says when it starts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Started {
    pub(crate) pid: u32,
    pub(crate) socket: PathBuf,
    pub(crate) codex_home: PathBuf,
    pub(crate) foreign_logins: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Event {
    Listening,
    ToldToStop,
    /// It has done what the last command said.
    Done,
    Asked {
        method: String,
        params: Value,
    },
}

#[derive(Debug, Serialize, Deserialize)]
enum Command {
    Listen,
    Exit,
    /// The thread is loaded, and works on a turn or not.
    Thread {
        id: String,
        works: bool,
    },
    /// The thread ended with an error of Codex itself, and runs no turn.
    Broken {
        id: String,
    },
    /// The id of the next thread that a client starts or forks.
    NextThread {
        id: String,
    },
    /// The person entered the code of the device sign-in.
    CompleteLogin,
}

/// The installed program, as the test holds it.
pub(crate) struct StandInCodex {
    pub(crate) executable: PathBuf,
    control: UnixListener,
}

impl StandInCodex {
    pub(crate) fn install(codex_home: &Path, control: &Path) -> Self {
        let selector = concat!(module_path!(), "::run_as_codex");
        let selector = selector.split_once("::").expect("a module").1;
        let executable =
            codex_native_integration::CodexPaths::from_codex_home(codex_home.to_owned())
                .managed_executable();
        let mut definitions = BTreeMap::new();
        for name in [
            "ThreadRead",
            "ThreadResume",
            "ThreadStart",
            "ThreadFork",
            "ThreadLoadedList",
            "TurnStart",
            "TurnSteer",
            "TurnInterrupt",
            "ThreadSetName",
        ] {
            definitions.insert(format!("{name}Params"), json!({"type":"object"}));
            definitions.insert(format!("{name}Response"), json!({"type":"object"}));
        }
        let schema = json!({"definitions": {
            "v2": definitions,
            "ServerRequest": {"type":"object","required":["id","method","params"]},
            "ServerNotification": {"type":"object","required":["method","params"]},
        }});
        let program = std::env::current_exe().expect("this program");
        let script = format!(
            r#"#!/bin/sh
if [ "$2" = generate-json-schema ]; then
cat > "$5/codex_app_server_protocol.schemas.json" <<'SCHEMA'
{schema}
SCHEMA
exit 0
fi
if [ "$1" = login ]; then
printf '{{"OPENAI_API_KEY":"%s"}}' "$(cat)" > "$CODEX_HOME/auth.json"
exit 0
fi
for endpoint; do :; done
export {CONTROL}='{control}' {ENDPOINT}="$endpoint"
exec '{program}' --exact '{selector}' --nocapture
"#,
            control = control.display(),
            program = program.display(),
        );
        std::fs::create_dir_all(executable.parent().expect("its folder")).expect("its folder");
        std::fs::write(&executable, script).expect("stand-in Codex");
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700))
            .expect("executable stand-in");
        Self {
            executable,
            control: UnixListener::bind(control).expect("control socket"),
        }
    }

    /// The next server that is started. It does not answer yet.
    pub(crate) async fn next_server(&self) -> StandInServer {
        let (connection, _) = self.control.accept().await.expect("a started server");
        let (events, commands) = connection.into_split();
        let mut events = BufReader::new(events).lines();
        let started = read(&mut events).await.expect("its first report");
        StandInServer {
            started,
            told_to_stop: 0,
            asked: Vec::new(),
            events,
            commands,
        }
    }
}

async fn read<T: for<'a> Deserialize<'a>>(
    lines: &mut Lines<BufReader<OwnedReadHalf>>,
) -> Option<T> {
    let line = lines.next_line().await.ok().flatten()?;
    Some(serde_json::from_str(&line).expect("a report"))
}

async fn write(to: &mut OwnedWriteHalf, message: &impl Serialize) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(message).map_err(std::io::Error::other)?;
    line.push(b'\n');
    to.write_all(&line).await
}

pub(crate) struct StandInServer {
    pub(crate) started: Started,
    /// How many signals it got.
    pub(crate) told_to_stop: usize,
    asked: Vec<String>,
    events: Lines<BufReader<OwnedReadHalf>>,
    commands: OwnedWriteHalf,
}

impl StandInServer {
    /// Its next report, or none once it is gone.
    pub(crate) async fn next(&mut self) -> Option<Event> {
        let event = read(&mut self.events).await;
        match &event {
            Some(Event::ToldToStop) => self.told_to_stop += 1,
            Some(Event::Asked { method, .. }) => self.asked.push(method.clone()),
            Some(Event::Listening | Event::Done) | None => {}
        }
        event
    }

    /// How often it was asked for this, as far as its reports were read.
    pub(crate) fn asked_so_far(&self, method: &str) -> usize {
        self.asked.iter().filter(|asked| *asked == method).count()
    }

    pub(crate) async fn until(&mut self, wanted: impl Fn(&Event) -> bool) -> Event {
        loop {
            let event = self.next().await.expect("the server is gone");
            if wanted(&event) {
                return event;
            }
        }
    }

    async fn tell(&mut self, command: &Command) {
        write(&mut self.commands, command)
            .await
            .expect("a running server");
    }

    pub(crate) async fn listen(&mut self) {
        self.tell(&Command::Listen).await;
        self.until(|event| *event == Event::Listening).await;
    }

    pub(crate) async fn thread(&mut self, id: &str, works: bool) {
        let id = id.to_owned();
        self.tell(&Command::Thread { id, works }).await;
        self.until(|event| *event == Event::Done).await;
    }

    pub(crate) async fn broken_thread(&mut self, id: &str) {
        let id = id.to_owned();
        self.tell(&Command::Broken { id }).await;
        self.until(|event| *event == Event::Done).await;
    }

    pub(crate) async fn next_thread(&mut self, id: &str) {
        let id = id.to_owned();
        self.tell(&Command::NextThread { id }).await;
        self.until(|event| *event == Event::Done).await;
    }

    pub(crate) async fn complete_login(&mut self) {
        self.tell(&Command::CompleteLogin).await;
        self.until(|event| *event == Event::Done).await;
    }

    /// The parameters of the next request with this method.
    pub(crate) async fn asked(&mut self, wanted: &str) -> Value {
        let event = self.until(
            |event| matches!(event, Event::Asked { method, .. } if method.as_str() == wanted),
        );
        match event.await {
            Event::Asked { params, .. } => params,
            Event::Listening | Event::ToldToStop | Event::Done => Value::Null,
        }
    }

    pub(crate) async fn exit(mut self) {
        self.tell(&Command::Exit).await;
        while self.next().await.is_some() {}
    }

    /// What it still reports until it is gone.
    pub(crate) async fn rest(mut self) -> Vec<Event> {
        let mut rest = Vec::new();
        while let Some(event) = self.next().await {
            rest.push(event);
        }
        rest
    }
}

#[derive(Default)]
struct State {
    /// The loaded threads, and whether each works on a turn.
    threads: BTreeMap<String, bool>,
    broken: Vec<String>,
    next_threads: VecDeque<String>,
    stopping: bool,
}

impl State {
    fn finished(&self) -> bool {
        self.stopping && !self.threads.values().any(|works| *works)
    }
}

fn held(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn turn_completed(thread: &str) -> String {
    let turn = json!({"id":"stand-in-turn","items":[],"status":"completed"});
    json!({"method":"turn/completed","params":{"threadId":thread,"turn":turn}}).to_string()
}

/// What the installed program runs. As a test of its own it does nothing.
#[tokio::test]
async fn run_as_codex() {
    let Some(control) = std::env::var_os(CONTROL) else {
        return;
    };
    let mut told = signal(SignalKind::terminate()).expect("signals");
    let control = UnixStream::connect(control).await.expect("the test");
    let (commands, mut reports) = control.into_split();
    let mut commands = BufReader::new(commands).lines();
    let endpoint = std::env::var(ENDPOINT).expect("an endpoint");
    let socket = PathBuf::from(endpoint.strip_prefix("unix://").expect("a unix socket"));
    let codex_home = PathBuf::from(std::env::var_os("CODEX_HOME").expect("a home"));
    let account = codex_home
        .file_name()
        .expect("an account")
        .to_string_lossy()
        .into_owned();
    let foreign = foreign_names()
        .filter(|name| std::env::var_os(name).is_some())
        .map(str::to_owned);
    let started = Started {
        pid: std::process::id(),
        socket: socket.clone(),
        foreign_logins: foreign.collect(),
        codex_home,
    };
    write(&mut reports, &started).await.expect("the test");
    let state = Arc::new(Mutex::new(State::default()));
    let (tell, mut events) = mpsc::unbounded_channel();
    let notices = broadcast::Sender::new(64);
    loop {
        // The real server finishes its turns, and a second signal cuts them off.
        if held(&state).finished() {
            while let Ok(event) = events.try_recv() {
                let _the_test_ended = write(&mut reports, &event).await;
            }
            exit(0);
        }
        tokio::select! {
            biased;
            Some(event) = events.recv() => {
                if write(&mut reports, &event).await.is_err() {
                    exit(3);
                }
            }
            _ = told.recv() => {
                let _the_test_ended = write(&mut reports, &Event::ToldToStop).await;
                if std::mem::replace(&mut held(&state).stopping, true) {
                    exit(4);
                }
            }
            command = read::<Command>(&mut commands) => match command {
                Some(Command::Listen) => {
                    let _none_left = std::fs::remove_file(&socket);
                    let listener = UnixListener::bind(&socket).expect("the account's socket");
                    let peer = Peer {
                        state: state.clone(),
                        account: account.clone(),
                        codex_home: started.codex_home.clone(),
                        tell: tell.clone(),
                        notices: notices.clone(),
                    };
                    tokio::spawn(serve(listener, peer));
                    let _the_test_ended = tell.send(Event::Listening);
                }
                Some(Command::Thread { id, works }) => {
                    let worked = held(&state).threads.insert(id.clone(), works);
                    if worked == Some(true) && !works {
                        let _nobody_listens = notices.send(turn_completed(&id));
                    }
                    let _the_test_ended = tell.send(Event::Done);
                }
                Some(Command::Broken { id }) => {
                    let mut state = held(&state);
                    state.threads.insert(id.clone(), false);
                    state.broken.push(id);
                    drop(state);
                    let _the_test_ended = tell.send(Event::Done);
                }
                Some(Command::NextThread { id }) => {
                    held(&state).next_threads.push_back(id);
                    let _the_test_ended = tell.send(Event::Done);
                }
                Some(Command::CompleteLogin) => {
                    let login = json!({"method":"account/login/completed",
                        "params":{"loginId":"stand-in","success":true}});
                    let _nobody_listens = notices.send(login.to_string());
                    let _the_test_ended = tell.send(Event::Done);
                }
                Some(Command::Exit) => exit(5),
                // The test is over.
                None => exit(3),
            }
        }
    }
}

#[derive(Clone)]
struct Peer {
    state: Arc<Mutex<State>>,
    account: String,
    codex_home: PathBuf,
    tell: mpsc::UnboundedSender<Event>,
    notices: broadcast::Sender<String>,
}

async fn serve(listener: UnixListener, peer: Peer) {
    while let Ok((stream, _)) = listener.accept().await {
        tokio::spawn(peer.clone().serve(stream));
    }
}

impl Peer {
    async fn serve(self, stream: UnixStream) {
        // A caller that only looks whether somebody answers sends nothing.
        let Ok(mut socket) = accept_async(stream).await else {
            return;
        };
        let mut notices = self.notices.subscribe();
        loop {
            let frame = tokio::select! {
                biased;
                Ok(notice) = notices.recv() => {
                    if socket.send(Message::text(notice)).await.is_err() {
                        return;
                    }
                    continue;
                }
                frame = socket.next() => frame,
            };
            let Some(Ok(frame)) = frame else {
                return;
            };
            let Ok(request) = serde_json::from_slice::<Value>(&frame.into_data()) else {
                continue;
            };
            let method = request.get("method").and_then(Value::as_str);
            let (Some(method), Some(id)) = (method, request.get("id")) else {
                continue;
            };
            let params = request.get("params").cloned().unwrap_or_default();
            let reply = match self.answer(method, &params) {
                Some(result) => json!({"id":id,"result":result}),
                None => json!({"id":id,"error":{"code":-32001,"message":"serverShuttingDown"}}),
            };
            let completes = method == "turn/start" && reply.get("result").is_some();
            let thread = params.get("threadId").and_then(Value::as_str);
            let completed = thread.filter(|thread| {
                completes && held(&self.state).threads.get(*thread) == Some(&false)
            });
            let completed = completed.map(turn_completed);
            let method = method.to_owned();
            let _the_test_ended = self.tell.send(Event::Asked { method, params });
            if socket.send(Message::text(reply.to_string())).await.is_err() {
                return;
            }
            if let Some(completed) = completed {
                let _this_client_listens = self.notices.send(completed);
            }
        }
    }

    fn has_api_key(&self) -> bool {
        let login = std::fs::read_to_string(self.codex_home.join("auth.json"));
        login.is_ok_and(|login| login.contains("OPENAI_API_KEY"))
    }

    /// No answer is a refusal: the server stops, or the test named no thread.
    fn answer(&self, method: &str, params: &Value) -> Option<Value> {
        let thread = params.get("threadId").and_then(Value::as_str);
        let mut state = held(&self.state);
        let broken = state.broken.clone();
        // A thread keeps its folder and model in the account's folder, as Codex keeps them.
        let stored = |id: &str| self.codex_home.join(format!("stand-in-{id}.json"));
        let described = |id: &str, works: Option<bool>| {
            let about = std::fs::read(stored(id)).unwrap_or_default();
            let about: Value = serde_json::from_slice(&about).unwrap_or_default();
            let status = match works {
                _ if broken.iter().any(|broken| broken == id) => "systemError",
                Some(true) => "active",
                Some(false) => "idle",
                None => "notLoaded",
            };
            json!({"id":id,"cwd":about.get("cwd"),"status":{"type":status},"turns":[],
                "model":about.get("model"),"reasoningEffort":"medium","createdAt":1})
        };
        Some(match method {
            "account/read" => json!({
                "requiresOpenaiAuth":true,
                "account":if self.has_api_key() {
                    json!({"type":"apiKey"})
                } else {
                    json!({"type":"chatgpt","email":null,"planType":"plus"})
                },
                "workspaceRouting":{
                    "chatgptAccountId":self.account,
                    "backendOrigin":"https://example.invalid",
                    "accountRoutingOverride":"NO_CONSTRAINT"
                }
            }),
            "account/login/start" => json!({
                "type":"chatgptDeviceCode","loginId":"stand-in",
                "verificationUrl":"https://example.invalid/device","userCode":"STAND-IN"
            }),
            "account/rateLimits/read" => json!({
                "ordinaryUsageAllowed":true,
                "rateLimits":{
                    "spendControlReached":false,
                    "secondary":{"usedPercent":1,"windowDurationMins":10080}
                }
            }),
            "thread/loaded/list" => {
                let loaded: Vec<&String> = state.threads.keys().collect();
                json!({"data":loaded,"nextCursor":null})
            }
            "thread/start" | "thread/fork" => {
                let id = state.next_threads.pop_front()?;
                state.threads.insert(id.clone(), false);
                let about = json!({"cwd":params.get("cwd"),"model":params.get("model")});
                std::fs::write(stored(&id), about.to_string()).expect("a stored thread");
                json!({"thread":described(&id, Some(false)),"cwd":params.get("cwd"),
                    "model":params.get("model"),"reasoningEffort":"medium"})
            }
            "thread/resume" => {
                let id = thread?.to_owned();
                let works = *state.threads.entry(id.clone()).or_insert(false);
                let thread = described(&id, Some(works));
                json!({"cwd":thread.get("cwd"),"model":thread.get("model"),
                    "reasoningEffort":"medium","thread":thread})
            }
            "thread/read" => {
                let id = thread?;
                json!({"thread":described(id, state.threads.get(id).copied())})
            }
            "turn/start" => {
                if state.stopping {
                    return None;
                }
                state.threads.insert(thread?.to_owned(), false);
                json!({"turn":{"id":"stand-in-turn","items":[],"status":"inProgress"}})
            }
            _ => json!({}),
        })
    }
}

/// Do `work`, and move the clock on by `step` each time the work waits that long.
pub(crate) async fn drive<T>(
    clock: &ManualClock,
    step: Duration,
    work: impl Future<Output = T>,
) -> T {
    let mut work = std::pin::pin!(work);
    loop {
        let due = clock.monotonic_now() + step;
        tokio::select! {
            biased;
            done = &mut work => return done,
            () = clock.not_due_check_now(due) => clock.advance(step).expect("the clock's range"),
        }
    }
}
