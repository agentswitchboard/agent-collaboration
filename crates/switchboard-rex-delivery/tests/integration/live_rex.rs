//! The whole way through the real Rex: a server of its own, a pane with a stand-in program, and
//! everything between a waiting message and the bytes that program receives. Never touches the
//! server of the person who runs it. See tests/README.md.
use crate::worker::{direct, notice, session};
use router_clock::ClockNow as _;
use router_clock::{RuntimeClock, SystemRuntimeClock, timeout};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use switchboard_message_custody::fallback_nudge::{
    FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload,
};
use switchboard_rex_delivery::{
    binding_registry::{RexBindingRegistry, RexChat, RexChatState},
    cli_adapter::CliRexDeliveryAdapter,
    domain::{
        REX_APPROVAL_NUDGE_TEXT, REX_INBOX_NUDGE_TEXT, RexFallbackConfig,
        RexInteractiveHarness as Harness, RexKeys, RexNudgeKind, RexNudgeOutcome as Outcome,
        RexSkipReason as Skip, RexUnavailableReason as Failure,
    },
    ports::{AncestorProcess, BoxFuture, ProcessAncestors, ProcessIncarnationPort, ProcessStart},
    ps_incarnation::PsProcessIncarnationAdapter,
    registrar::{RexBindRequest, RexBindingRegistrar, RexServices},
    test_support::FakeRex,
    worker::{RexFallbackNudgeHandle, RexFallbackNudgeWorker},
};
use tokio_util::sync::CancellationToken;

const PATIENCE: Duration = Duration::from_secs(20);
pub(super) const INSTALLED: &str = "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex";
/// A terminal answers this only after it has read all that was written before it.
const ASK_WHETHER_SEEN: &str = "\u{1b}[5n";
const SEEN: &[u8] = b"\x1b[0n";
const STAND_IN_FOLDER: &str = "REX_TEST_STAND_IN_FOLDER";

/// A Rex server that only this test knows.
struct OwnRex {
    folder: tempfile::TempDir,
    program: PathBuf,
    server: tokio::process::Child,
    clock: Arc<SystemRuntimeClock>,
}
impl OwnRex {
    async fn start() -> Self {
        let program = std::env::var_os("REX_TEST_PROGRAM").map_or_else(
            || std::env::home_dir().unwrap().join(INSTALLED),
            PathBuf::from,
        );
        // A private folder without links on its way, as the product demands of a real one.
        let folder = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(folder.path().join("init.lua"), "").unwrap();
        let clock = Arc::new(SystemRuntimeClock::default());
        let server = Self::serve(&program, folder.path());
        let own = Self {
            folder,
            program,
            server,
            clock,
        };
        own.wait_until("the server answers", async || {
            own.try_rex(&["server", "status", "--json"]).await.is_some()
        })
        .await;
        assert_eq!(
            own.rex(&["ls", "--json"]).await["sessions"],
            serde_json::json!([])
        );
        own
    }
    fn serve(program: &Path, folder: &Path) -> tokio::process::Child {
        tokio::process::Command::new(program)
            .args(["server", "run", "--listen"])
            .arg(format!("unix://{}/s", folder.display()))
            .arg("--state-dir")
            .arg(folder.join("state"))
            .args(["--restore=false", "--no-fs", "--config"])
            .arg(folder.join("init.lua"))
            .env_clear()
            .env("HOME", folder)
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    }
    fn address(&self) -> String {
        format!("unix://{}/s", self.folder.path().display())
    }
    async fn try_rex(&self, arguments: &[&str]) -> Option<Value> {
        let output = timeout(
            self.clock.as_ref(),
            PATIENCE,
            tokio::process::Command::new(&self.program)
                .args(["--autostart=false", "-S", &self.address()])
                .args(arguments)
                .env_clear()
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        output
            .status
            .success()
            // Some commands say nothing when they are done.
            .then(|| serde_json::from_slice(&output.stdout).unwrap_or(Value::Null))
    }
    async fn rex(&self, arguments: &[&str]) -> Value {
        self.try_rex(arguments).await.unwrap()
    }
    async fn wait_until(&self, what: &str, mut done: impl AsyncFnMut() -> bool) {
        let waited = timeout(self.clock.as_ref(), PATIENCE, async {
            while !done().await {
                self.clock.sleep_for(Duration::from_millis(50)).await;
            }
        });
        assert!(waited.await.is_ok(), "waited in vain until {what}");
    }
    /// Opens a pane with this test program under the name of an agent's program.
    async fn open_stand_in(&self, name: &str, screens: &str) -> StandIn {
        let folder = self.folder.path().join(format!("{name}-pane"));
        fs::create_dir(&folder).unwrap();
        let program = folder.join(name);
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let selector = format!("{}::stand_in_program", module_path!());
        let (_, selector) = selector.split_once("::").unwrap();
        let variable = format!("{STAND_IN_FOLDER}={}", folder.display());
        let program = program.display().to_string();
        let opened = self
            .rex(&[
                "new",
                name,
                "--shell=none",
                "--json",
                "--env",
                &variable,
                "--",
                &program,
                selector,
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .await;
        let block = opened["initial_windows"][0]["block_ids"][0]
            .as_str()
            .unwrap();
        let pane = StandIn {
            block: block.to_owned(),
            folder,
        };
        // Also the proof that the selector found the stand-in: nothing else opens this socket.
        self.wait_until("the stand-in draws its screen", async || {
            pane.folder.join("control").exists()
        })
        .await;
        pane.show(screens, "empty");
        pane
    }
}

struct StandIn {
    block: String,
    folder: PathBuf,
}
impl StandIn {
    fn ask(&self, request: &[u8]) {
        let mut stream = UnixStream::connect(self.folder.join("control")).unwrap();
        stream.write_all(request).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert_eq!(answer, "done");
    }
    fn show(&self, program: &str, state: &str) {
        self.ask(format!("show {program}/{state}").as_bytes());
    }
    fn received(&self) -> Vec<u8> {
        fs::read(self.folder.join("received")).unwrap_or_default()
    }
    async fn pid(&self, rex: &OwnRex) -> i32 {
        let process = rex
            .rex(&["block", "call", "-b", &self.block, "process", "{}"])
            .await;
        i32::try_from(process["foreground"]["pid"].as_i64().unwrap()).unwrap()
    }
    async fn vt_screen(&self, rex: &OwnRex) -> String {
        let params = serde_json::json!({
            "format": "vt",
            "area": {"from": {"tag": "active", "x": 0, "y": 0}},
            "trim": true,
            "extra_cursor": true
        })
        .to_string();
        let reply = rex
            .rex(&["block", "call", "-b", &self.block, "format", &params])
            .await;
        reply["content"].as_str().unwrap().to_owned()
    }
}
fn recorded(screen: &str) -> String {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/screens")
        .join(format!("{screen}.json"));
    let reply: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    format!("\u{1b}[H\u{1b}[2J{}", reply["content"].as_str().unwrap())
}
fn pasted(line: &str) -> Vec<u8> {
    format!("\u{1b}[200~{line}\u{1b}[201~").into_bytes()
}
fn submitted(line: &str) -> Vec<u8> {
    [pasted(line), b"\r".to_vec()].concat()
}

/// Not a test: the program in the pane. It draws recorded screens and keeps every byte it gets.
#[test]
#[ignore = "runs only as the program in a pane of the live test"]
fn stand_in_program() {
    let Some(folder) = std::env::var_os(STAND_IN_FOLDER).map(PathBuf::from) else {
        return;
    };
    let stty = |modes: &str| {
        let done = std::process::Command::new("/bin/stty")
            .args(modes.split(' '))
            .status();
        assert!(done.unwrap().success());
    };
    let draw = |text: &str| {
        let mut screen = std::io::stdout();
        screen.write_all(text.as_bytes()).unwrap();
        screen.flush().unwrap();
    };
    stty("raw -echo");
    draw("\u{1b}[?2004h");
    let received = folder.join("received");
    let acts_as_cursor = folder.join("cursor").exists();
    if !acts_as_cursor {
        draw("\u{1b}]7501;state=idle\u{1b}\\");
    }
    let (seen, drawn) = std::sync::mpsc::channel();
    let owner_types = folder.join("owner-types");
    std::thread::spawn(move || {
        let mut all = Vec::new();
        let mut buffer = [0_u8; 4096];
        while let Ok(count @ 1..) = std::io::stdin().read(&mut buffer) {
            let before = all.len();
            all.extend_from_slice(buffer.get(..count).unwrap());
            while let Some(at) = all.windows(SEEN.len()).position(|part| part == SEEN) {
                all.drain(at..at + SEEN.len());
                seen.send(()).unwrap();
            }
            // The terminal's own answer is no key: it must not draw anything over what a test shows.
            if all.len() == before {
                continue;
            }
            if acts_as_cursor && all.ends_with(b"\x1b[201~") {
                draw(&recorded(if owner_types.exists() {
                    "cursor/draft"
                } else {
                    "cursor/our-line"
                }));
            } else if acts_as_cursor && all.ends_with(b"\r") {
                draw(&recorded("cursor/empty"));
            }
            // Written last: who reads it knows that the answer is drawn.
            fs::write(&received, &all).unwrap();
        }
    });
    let control = UnixListener::bind(folder.join("control")).unwrap();
    for stream in control.incoming() {
        let mut stream = stream.unwrap();
        let mut request = String::new();
        stream.read_to_string(&mut request).unwrap();
        match request.split_once(' ').unwrap() {
            ("show", screen) => {
                draw(&recorded(screen));
                draw(ASK_WHETHER_SEEN);
                drawn.recv().unwrap();
            }
            ("write", text) => {
                draw(text);
                draw(ASK_WHETHER_SEEN);
                drawn.recv().unwrap();
            }
            ("stty", modes) => stty(modes),
            ("exit", _) => std::process::exit(0),
            (other, _) => panic!("unknown request {other}"),
        }
        stream.write_all(b"done").unwrap();
    }
}

// Only the Router's position changes. Rex and ps still identify the actual pane and caller.
struct ForegroundRouter(PsProcessIncarnationAdapter, i32);
impl ProcessIncarnationPort for ForegroundRouter {
    fn inspect_ancestors<'a>(
        &'a self,
        pids: &'a [i32],
    ) -> BoxFuture<'a, Option<Vec<AncestorProcess>>> {
        self.0.inspect_ancestors(pids)
    }
    fn router_pid(&self) -> Option<i32> {
        Some(self.1)
    }
    fn owner_uid(&self) -> u32 {
        self.0.owner_uid()
    }
    fn started_at(&self, pid: i32) -> BoxFuture<'_, ProcessStart> {
        self.0.started_at(pid)
    }
    fn with_ancestors(&self, caller: i32) -> BoxFuture<'_, ProcessAncestors> {
        self.0.with_ancestors(caller)
    }
}

#[tokio::test]
#[ignore = "needs Rex 1.0.2 or later on this Mac; starts a server of its own"]
async fn only_a_router_in_the_caller_to_foreground_chain_prevents_binding() {
    let rex = OwnRex::start().await;
    let pane = rex.open_stand_in("claude", "claude").await;
    let mut router = Router::start(&rex, Arc::new(FakeRex::default()));
    let process = router.registrar.services.process.clone();
    let clock = router.registrar.services.clock.clone();
    router.registrar.services.process = Arc::new(ForegroundRouter(
        PsProcessIncarnationAdapter(clock),
        pane.pid(&rex).await,
    ));
    assert_eq!(
        router.bind(&rex, 1, Harness::Claude, &pane).await,
        Err(Failure::ChatNotInPane)
    );
    let registry = &router.registrar.services.registry;
    assert!(registry.get(&session(1)).is_none());
    assert!(!registry.is_presence_unknown(&session(1)));
    assert!(router.fake.state().saved.is_empty());

    // The test runner started Rex and sits above the foreground program.
    router.registrar.services.process = process;
    router.bind(&rex, 1, Harness::Claude, &pane).await.unwrap();
    assert!(
        router
            .registrar
            .services
            .registry
            .get(&session(1))
            .is_some()
    );
    router.stop.cancel();
}
pub(super) struct Router {
    fake: Arc<FakeRex>,
    port: Arc<RexFallbackNudgeHandle>,
    registrar: RexBindingRegistrar,
    stop: CancellationToken,
}
impl Router {
    fn start(rex: &OwnRex, fake: Arc<FakeRex>) -> Self {
        Self::around(rex.program.clone(), rex.clock.clone(), fake)
    }
    pub(super) fn around(
        program: PathBuf,
        clock: Arc<SystemRuntimeClock>,
        fake: Arc<FakeRex>,
    ) -> Self {
        let config = RexFallbackConfig {
            enabled: true,
            cooldown_secs: 0,
            rex_binary_path: Some(program),
            ..Default::default()
        };
        let clock: Arc<dyn RuntimeClock> = clock;
        let services = RexServices {
            nudge_enabled: config.enabled,
            registry: RexBindingRegistry::new(fake.clone()),
            delivery: Arc::new(CliRexDeliveryAdapter::new(
                clock.clone(),
                config.rex_binary_path.clone(),
                None,
            )),
            process: Arc::new(PsProcessIncarnationAdapter(clock.clone())),
            admission: fake.clone(),
            open_chat: fake.clone(),
            clock,
        };
        let (port, worker) = RexFallbackNudgeWorker::new(services.clone(), config);
        let stop = CancellationToken::new();
        tokio::spawn(worker.run(stop.clone()));
        Self {
            fake,
            port,
            registrar: RexBindingRegistrar { services },
            stop,
        }
    }
    async fn bind(
        &self,
        rex: &OwnRex,
        chat: u16,
        harness: Harness,
        pane: &StandIn,
    ) -> Result<(), Failure> {
        let pid = pane.pid(rex).await;
        self.bind_at(&rex.address(), chat, harness, &pane.block, pid)
            .await
    }
    pub(super) async fn bind_at(
        &self,
        server: &str,
        chat: u16,
        harness: Harness,
        block: &str,
        peer_pid: i32,
    ) -> Result<(), Failure> {
        self.registrar
            .bind(RexBindRequest {
                session: session(chat),
                harness,
                server,
                block,
                peer_uid: rustix::process::geteuid().as_raw(),
                peer_pid,
            })
            .await
    }
    fn chat(&self, chat: u16) -> RexChat {
        let chats = self.registrar.services.registry.report();
        let found = chats.into_iter().find(|(found, _)| *found == session(chat));
        found.unwrap().1
    }
    /// Lets something wait for the chat and answers how the try ended.
    async fn tell(&self, rex: &OwnRex, chat: u16, payload: WaitingFallbackPayload) -> Outcome {
        self.tell_with(&rex.clock, chat, payload).await
    }
    pub(super) async fn tell_with(
        &self,
        clock: &SystemRuntimeClock,
        chat: u16,
        payload: WaitingFallbackPayload,
    ) -> Outcome {
        let before = self.chat(chat).last_try.map(|tried| tried.at_ms);
        // Two tries within one millisecond could not be told apart.
        while before == Some(clock.utc_now().timestamp_millis()) {
            clock.sleep_for(Duration::from_millis(1)).await;
        }
        self.port.enqueue_waiting(WaitingFallbackBatch {
            target: session(chat),
            payload,
        });
        let ended = timeout(clock, PATIENCE, async {
            while self.chat(chat).last_try.map(|tried| tried.at_ms) == before {
                clock.sleep_for(Duration::from_millis(50)).await;
            }
        });
        assert!(ended.await.is_ok(), "waited in vain until the try ended");
        self.chat(chat).last_try.unwrap().outcome
    }
}

#[tokio::test]
#[ignore = "needs Rex 1.0.2 or later on this Mac; starts a server of its own"]
async fn a_waiting_message_becomes_one_submitted_line_and_every_refusal_sends_nothing() {
    let rex = OwnRex::start().await;
    let pane = rex.open_stand_in("claude", "claude").await;
    let router = Router::start(&rex, Arc::new(FakeRex::default()));
    assert_eq!(
        router.bind(&rex, 1, Harness::Codex, &pane).await,
        Err(Failure::OtherProgramInPane)
    );
    router.bind(&rex, 1, Harness::Claude, &pane).await.unwrap();
    assert_eq!(
        router.tell(&rex, 1, direct(1)).await,
        Outcome::Nudged(RexNudgeKind::Inbox)
    );
    let mut expected = submitted(REX_INBOX_NUDGE_TEXT);
    assert_eq!(pane.received(), expected);

    // Nobody looks at this pane. Each state is the only thing that changed.
    let refusals: [(&str, &str, Skip); 10] = [
        (
            "write \u{1b}]7501;state=working\u{1b}\\",
            "write \u{1b}]7501;state=done\u{1b}\\",
            Skip::ProgramWorking,
        ),
        (
            "write \u{1b}]7501;state=error\u{1b}\\",
            "write \u{1b}]7501;state=idle\u{1b}\\",
            Skip::StoppedWithError,
        ),
        // Line by line with an echo, but without signals: also not a program's own input line.
        (
            "stty icanon -isig echo",
            "stty raw -echo",
            Skip::CookedShellMode,
        ),
        (
            "show claude/draft",
            "show claude/empty",
            Skip::ComposerNonEmpty,
        ),
        (
            "show claude/list-of-sessions",
            "show claude/empty",
            Skip::ComposerUnrecognized,
        ),
        (
            "show claude/permission",
            "show claude/empty",
            Skip::ComposerUnrecognized,
        ),
        (
            "write \u{1b}]7501;state=blocked:kind=permission\u{1b}\\",
            "write \u{1b}]7501;state=idle\u{1b}\\",
            Skip::BlockedOnUserPrompt,
        ),
        (
            "stty icanon isig echo",
            "stty raw -echo",
            Skip::CookedShellMode,
        ),
        ("stty icanon -echo", "stty raw -echo", Skip::PasswordPrompt),
        ("write \u{1b}[2h", "write \u{1b}[2l", Skip::KeyboardDisabled),
    ];
    for (number, (change, undo, reason)) in (10..).zip(refusals) {
        pane.ask(change.as_bytes());
        assert_eq!(
            router.tell(&rex, 1, direct(number)).await,
            Outcome::SkippedForegroundMismatch(reason),
            "{change}"
        );
        assert_eq!(pane.received(), expected, "{change}");
        pane.ask(undo.as_bytes());
    }
    assert_eq!(
        router.tell(&rex, 1, notice(30)).await,
        Outcome::Nudged(RexNudgeKind::Approval)
    );
    expected.extend(submitted(REX_APPROVAL_NUDGE_TEXT));
    assert_eq!(pane.received(), expected);

    // A new run of the Router knows the pane from the store.
    router.stop.cancel();
    let router = Router::start(&rex, router.fake.clone());
    rex.wait_until("the saved pane is taken over", async || {
        router
            .registrar
            .services
            .registry
            .get(&session(1))
            .is_some()
    })
    .await;
    assert_eq!(
        router.tell(&rex, 1, direct(40)).await,
        Outcome::Nudged(RexNudgeKind::Inbox)
    );
    expected.extend(submitted(REX_INBOX_NUDGE_TEXT));
    assert_eq!(pane.received(), expected);

    router.fake.state().admitted = false;
    assert_eq!(
        router.tell(&rex, 1, direct(50)).await,
        Failure::NotAdmitted.into()
    );
    router.fake.state().admitted = true;
    assert!(matches!(router.chat(1).state, RexChatState::Bound(_)));
    rex.rex(&["block", "close", &pane.block]).await;
    let closed = router.tell(&rex, 1, direct(51)).await;
    assert_eq!(closed, Failure::BlockClosed.into());
    assert!(matches!(router.chat(1).state, RexChatState::NotBound(_)));
    assert!(router.fake.state().saved.is_empty());
    assert_eq!(pane.received(), expected);
}

#[tokio::test]
#[ignore = "needs Rex 1.0.2 or later on this Mac; starts a server of its own"]
async fn cursor_gets_enter_only_when_the_line_stood_alone() {
    let rex = OwnRex::start().await;
    let pane = rex.open_stand_in("cursor", "cursor").await;
    let router = Router::start(&rex, Arc::new(FakeRex::default()));
    router.bind(&rex, 1, Harness::Cursor, &pane).await.unwrap();
    assert_eq!(
        router.tell(&rex, 1, direct(1)).await,
        Outcome::Nudged(RexNudgeKind::Inbox)
    );
    let mut expected = submitted(REX_INBOX_NUDGE_TEXT);
    rex.wait_until("Cursor took the line", async || pane.received() == expected)
        .await;
    // Also while our own line stands there, left behind by an earlier try.
    for state in ["working", "working-with-our-line"] {
        pane.show("cursor", state);
        assert_eq!(
            router.tell(&rex, 1, direct(2)).await,
            Skip::ProgramWorking.into(),
            "{state}"
        );
    }
    // The owner types while our line arrives.
    pane.show("cursor", "empty");
    fs::write(pane.folder.join("owner-types"), "").unwrap();
    assert_eq!(
        router.tell(&rex, 1, direct(3)).await,
        Failure::LineLeftUnsent.into()
    );
    expected.extend(pasted(REX_INBOX_NUDGE_TEXT));
    assert_eq!(pane.received(), expected);
    // The owner took the own text away again. Only our Enter is missing.
    pane.show("cursor", "our-line");
    assert_eq!(
        router.tell(&rex, 1, direct(4)).await,
        Outcome::Nudged(RexNudgeKind::Inbox)
    );
    expected.push(b'\r');
    assert_eq!(pane.received(), expected);
}

#[tokio::test]
#[ignore = "needs Rex 1.0.2 or later on this Mac; starts a server of its own"]
async fn no_key_lands_between_our_line_and_its_enter() {
    const LINES: usize = 12;
    let rex = Arc::new(OwnRex::start().await);
    let pane = rex.open_stand_in("claude", "claude").await;
    let router = Router::start(&rex, Arc::new(FakeRex::default()));
    router.bind(&rex, 1, Harness::Claude, &pane).await.unwrap();
    let binding = router.registrar.services.registry.get(&session(1)).unwrap();
    let typing = CancellationToken::new();
    let owners: Vec<_> = (0..3)
        .map(|_| {
            let (rex, typing, block) = (rex.clone(), typing.clone(), pane.block.clone());
            tokio::spawn(async move {
                while !typing.is_cancelled() {
                    let key = r#"{"parts":[{"text":"x"}]}"#;
                    rex.rex(&["block", "call", "-b", &block, "input", key])
                        .await;
                }
            })
        })
        .collect();
    for _ in 0..LINES {
        router
            .registrar
            .services
            .delivery
            .type_keys(&binding.target, RexKeys::LineAndEnter(RexNudgeKind::Inbox))
            .await
            .unwrap();
    }
    typing.cancel();
    for owner in owners {
        owner.await.unwrap();
    }
    let line = String::from_utf8(submitted(REX_INBOX_NUDGE_TEXT)).unwrap();
    let received = || String::from_utf8(pane.received()).unwrap();
    rex.wait_until("all lines arrived whole", async || {
        received().matches(&line).count() == LINES
    })
    .await;
    let received = received();
    let others = received.replace(&line, "");
    assert!(others.len() > LINES && others.chars().all(|key| key == 'x'));
}

#[tokio::test]
#[ignore = "needs Rex 1.0.2 or later on this Mac; starts a server of its own"]
async fn a_restarted_rex_is_noticed_and_nothing_is_sent() {
    let mut rex = OwnRex::start().await;
    let pane = rex.open_stand_in("claude", "claude").await;
    let router = Router::start(&rex, Arc::new(FakeRex::default()));
    router.bind(&rex, 1, Harness::Claude, &pane).await.unwrap();
    rex.server.kill().await.unwrap();
    let unanswered = router.tell(&rex, 1, direct(1)).await;
    assert_eq!(unanswered, Failure::ServerUnreachable.into());
    rex.server = OwnRex::serve(&rex.program, rex.folder.path());
    rex.wait_until("the new server answers", async || {
        rex.try_rex(&["server", "status", "--json"]).await.is_some()
    })
    .await;
    assert_eq!(
        router.tell(&rex, 1, direct(1)).await,
        Failure::ServerRestarted.into()
    );
    assert!(router.fake.state().saved.is_empty());
    assert!(pane.received().is_empty());
}

#[tokio::test]
#[ignore = "needs Rex 1.0.2 or later on this Mac; starts a server of its own"]
async fn half_written_text_stays_untouched_in_each_program() {
    let rex = OwnRex::start().await;
    let router = Router::start(&rex, Arc::new(FakeRex::default()));
    for (chat, name, screens, harness) in [
        (1, "claude", "claude", Harness::Claude),
        (2, "codex", "codex", Harness::Codex),
        (3, "agy", "antigravity", Harness::Antigravity),
        (4, "cursor", "cursor", Harness::Cursor),
    ] {
        let pane = rex.open_stand_in(name, screens).await;
        router.bind(&rex, chat, harness, &pane).await.unwrap();
        for state in [
            "draft",
            "draft-cursor-at-start",
            "one-letter-cursor-at-start",
            "narrow-draft",
        ] {
            pane.show(screens, state);
            assert_eq!(
                router.tell(&rex, chat, direct(1)).await,
                Skip::ComposerNonEmpty.into(),
                "{name} {state}"
            );
            assert!(pane.received().is_empty(), "{name} {state}");
        }
        pane.show(screens, "empty");
        assert_eq!(
            router.tell(&rex, chat, direct(1)).await,
            Outcome::Nudged(RexNudgeKind::Inbox),
            "{name}"
        );
        assert_eq!(pane.received(), submitted(REX_INBOX_NUDGE_TEXT), "{name}");
    }
}

#[tokio::test]
#[ignore = "needs Rex 1.0.2 or later on this Mac; starts a server of its own"]
async fn a_program_that_updates_itself_keeps_its_binding() {
    let rex = OwnRex::start().await;
    let pane = rex.open_stand_in("agy", "antigravity").await;
    let router = Router::start(&rex, Arc::new(FakeRex::default()));
    router
        .bind(&rex, 1, Harness::Antigravity, &pane)
        .await
        .unwrap();
    let bound = |router: &Router| {
        let binding = router.registrar.services.registry.get(&session(1));
        binding.map(|binding| binding.binding_id)
    };
    let first = bound(&router);
    let sent = Outcome::Nudged(RexNudgeKind::Inbox);
    assert_eq!(router.tell(&rex, 1, direct(1)).await, sent);
    let running = pane.folder.join("agy");
    let replaced = pane.folder.join("agy.123.old");
    fs::rename(&running, &replaced).unwrap();
    assert_eq!(router.tell(&rex, 1, direct(2)).await, sent);
    assert_eq!(bound(&router), first);
    // A chat that asks for the first time now is known as well, and takes the pane.
    for chat in [2, 1] {
        router
            .bind(&rex, chat, Harness::Antigravity, &pane)
            .await
            .unwrap();
        assert!(matches!(router.chat(chat).state, RexChatState::Bound(_)));
        assert!(matches!(
            router.chat(3 - chat).state,
            RexChatState::NotBound(_)
        ));
    }
    let binding = bound(&router);
    fs::remove_file(&replaced).unwrap();
    assert_eq!(router.tell(&rex, 1, direct(3)).await, sent);
    // Another run of the Router has only the saved pane.
    router.stop.cancel();
    let router = Router::start(&rex, router.fake.clone());
    rex.wait_until("the saved pane is taken over", async || {
        bound(&router).is_some()
    })
    .await;
    assert_eq!(router.tell(&rex, 1, direct(4)).await, sent);
    assert_eq!(bound(&router), binding);
    assert_eq!(pane.received(), submitted(REX_INBOX_NUDGE_TEXT).repeat(4));
}

#[tokio::test]
#[ignore = "needs Rex 1.0.2 or later on this Mac; starts a server of its own"]
async fn idle_antigravity_with_split_osc52_rule_overlay_is_nudged_and_guards_hold() {
    let rex = OwnRex::start().await;
    let pane = rex.open_stand_in("agy", "antigravity").await;
    let router = Router::start(&rex, Arc::new(FakeRex::default()));
    router
        .bind(&rex, 1, Harness::Antigravity, &pane)
        .await
        .unwrap();
    pane.ask("write \u{1b}]7501;state=done\u{1b}\\".as_bytes());

    let mut expected = Vec::new();
    for (number, (raw_tail, visible_tail)) in (1..).zip([
        ("XhhbXBsZSB0YWlsZQ==\u{07}", "XhhbXBsZSB0YWlsZQ=="),
        ("]52;c;Y29uY2VwdHVhbA==\u{1b}\\", "]52;c;Y29uY2VwdHVhbA=="),
        ("Y29uY2VwdHVhbA\u{07}", "Y29uY2VwdHVhbA"),
    ]) {
        pane.show("antigravity", "empty");
        pane.ask(format!("write \u{1b}[10;1H{raw_tail}\u{1b}[9;3H").as_bytes());
        let vt = pane.vt_screen(&rex).await;
        assert!(
            vt.contains(visible_tail),
            "expected Rex vt screen to carry overlay {visible_tail:?}, got:\n{vt}"
        );
        assert_eq!(
            router.tell(&rex, 1, direct(number)).await,
            Outcome::Nudged(RexNudgeKind::Inbox),
            "idle Antigravity with split OSC 52 tail {visible_tail:?}"
        );
        expected.extend(submitted(REX_INBOX_NUDGE_TEXT));
        assert_eq!(pane.received(), expected, "{visible_tail:?}");
    }

    // Draft + split OSC 52 overlay stays blocked as ComposerNonEmpty.
    pane.show("antigravity", "draft");
    pane.ask("write \u{1b}[10;1HXhhbXBsZSB0YWlsZQ==\u{07}\u{1b}[9;14H".as_bytes());
    let draft_vt = pane.vt_screen(&rex).await;
    assert!(draft_vt.contains("XhhbXBsZSB0YWlsZQ=="));
    assert_eq!(
        router.tell(&rex, 1, direct(10)).await,
        Skip::ComposerNonEmpty.into()
    );
    assert_eq!(pane.received(), expected);

    // Working + split OSC 52 overlay stays blocked by the turn guard (ProgramWorking).
    pane.show("antigravity", "empty");
    pane.ask("write \u{1b}[10;1HXhhbXBsZSB0YWlsZQ==\u{07}\u{1b}[9;3H".as_bytes());
    pane.ask("write \u{1b}]7501;state=working\u{1b}\\".as_bytes());
    assert_eq!(
        router.tell(&rex, 1, direct(11)).await,
        Skip::ProgramWorking.into()
    );
    assert_eq!(pane.received(), expected);
    pane.ask("write \u{1b}]7501;state=done\u{1b}\\".as_bytes());

    // Non-OSC52 text with spaces on the lower rule stays blocked as ComposerUnrecognized.
    pane.show("antigravity", "empty");
    pane.ask("write \u{1b}[10;1Hnot osc52 text\u{1b}[9;3H".as_bytes());
    let bad_vt = pane.vt_screen(&rex).await;
    assert!(bad_vt.contains("not osc52 text"));
    assert_eq!(
        router.tell(&rex, 1, direct(12)).await,
        Skip::ComposerUnrecognized.into()
    );
    assert_eq!(pane.received(), expected);
}
