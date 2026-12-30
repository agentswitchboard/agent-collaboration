//! Drive one history across three clients. Only process identity and liveness are simulated.
use claude_code_peer_messaging::{ClaudeCodeSessionRegistry, ClaudeRunSessionObservation};
use collaboration_mcp::{
    CollaborationApiConfig, CollaborationApiListener, FixedRouterExecutableRelation, LocalCallers,
    LocalPeerObserver, LookPlace, ObservedConnection, collaboration_api_router,
    serve_local_collaboration_api,
};
use collaboration_protocol::{EndpointRef, McpEndpoint, RouterExecutableRelation, SessionRef};
use collaboration_service::{ApplicationFixture, SessionMcpTokenRegistry};
use hegel::generators as gs;
use serde_json::{Value, json};
use std::{
    fs,
    future::{Future, ready},
    io::Read,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex},
};
use switchboard_harness_baseline::{
    ClaudeRunSessionClaim, ObservedProcessSignature, ObservedRunKey, ObservedSignatureCategory,
};
use tokio_util::sync::CancellationToken;

const SERVICE: &str = "019f0000-0000-7000-8000-000000002521";
const EPOCH: &str = "019f0000-0000-7000-8000-000000002522";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Program {
    Claude,
    Codex,
    Antigravity,
}

struct Processes {
    program: Program,
    caller: i32,
    live: [Option<i32>; 2],
    probed_claude_history: bool,
}

struct Inspector {
    processes: Mutex<Processes>,
    registry: ClaudeCodeSessionRegistry,
}

type Reply<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

impl LocalPeerObserver for Inspector {
    fn inspect_connection(
        &self,
        _: SocketAddr,
        _: SocketAddr,
        _: LookPlace,
    ) -> Reply<'_, ObservedConnection> {
        let process = self.processes.lock().unwrap().caller;
        let run = ObservedRunKey {
            process,
            started_seconds: 59,
            started_microseconds: 42,
        };
        Box::pin(ready(ObservedConnection::from_ancestry(run, vec![], true)))
    }

    fn process_signature(
        &self,
        _: ObservedRunKey,
    ) -> Reply<'_, Result<ObservedProcessSignature, String>> {
        let (team, id) = match self.processes.lock().unwrap().program {
            Program::Claude => ("Q6L2SF6YDW", "com.anthropic.claude-code"),
            Program::Codex => ("2DC432GLL2", "codex"),
            Program::Antigravity => ("EQHXZ8M8AV", "cli"),
        };
        Box::pin(ready(Ok(ObservedProcessSignature {
            status_flags: 0x10001,
            category: ObservedSignatureCategory::DeveloperId,
            team_id: Some(team.into()),
            identifier: Some(id.into()),
            cdhash_hex: None,
            entitlement_keys: vec![],
            has_non_empty_der_entitlements: false,
        })))
    }

    fn lookup_claude_session(&self, run: ObservedRunKey) -> Reply<'_, ClaudeRunSessionClaim> {
        let live = self.processes.lock().unwrap().live;
        let record = self.registry.observe_run_session(
            u32::try_from(run.process).unwrap(),
            run.started_seconds,
            |pid, start| start == Some(59) && live.contains(&Some(i32::try_from(pid).unwrap())),
        );
        let ClaudeRunSessionObservation::Matched {
            session_id,
            conflicting_live_pids,
        } = record
        else {
            return Box::pin(ready(ClaudeRunSessionClaim::Unreadable));
        };
        Box::pin(ready(ClaudeRunSessionClaim::Matched {
            session_id: session_id.into(),
            conflicting_live_pids: conflicting_live_pids
                .into_iter()
                .map(|p| i32::try_from(p).unwrap())
                .collect(),
        }))
    }

    fn is_run_alive(&self, run: ObservedRunKey) -> Reply<'_, bool> {
        let mut processes = self.processes.lock().unwrap();
        if processes.program == Program::Claude {
            processes.probed_claude_history = true;
        }
        Box::pin(ready(processes.live.contains(&Some(run.process))))
    }
}

struct Listener {
    inspector: Arc<Inspector>,
    client: reqwest::Client,
    url: String,
    events: fs::File,
    next_pid: i32,
    shutdown: CancellationToken,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
    _directory: tempfile::TempDir,
    _subscriber: tracing::subscriber::DefaultGuard,
}

impl Listener {
    async fn start() -> Self {
        switchboard_outbound_tls::install_post_quantum_tls_provider().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("events");
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(Arc::new(fs::File::create(&log).unwrap()))
            .finish();
        let guard = tracing::subscriber::set_default(subscriber);
        let tokens = Arc::new(SessionMcpTokenRegistry::new());
        for chat in ["a", "b"] {
            tokens.admit_interactive_chat(&SessionRef {
                endpoint: EndpointRef {
                    service_id: SERVICE.to_owned().try_into().unwrap(),
                    endpoint_id: "codex-local".to_owned().try_into().unwrap(),
                },
                session_id: chat.to_owned().try_into().unwrap(),
            });
        }
        let shutdown = CancellationToken::new();
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        let config = CollaborationApiConfig {
            application: ApplicationFixture::new(SERVICE, EPOCH).unwrap().build(),
            service_directory: directory.path().to_owned(),
            native_definitions: None,
            router_executable_check: Arc::new(FixedRouterExecutableRelation(
                RouterExecutableRelation::Match,
            )),
            mcp_token_authenticator: Some(tokens),
            session_read: None,
            concurrent_requests: 4,
            shutdown: shutdown.clone(),
        };
        let api = collaboration_api_router(
            &config,
            CollaborationApiListener::LoopbackTcp {
                address,
                allow_switchboard_ticket: false,
            },
        );
        let inspector = Arc::new(Inspector {
            processes: Mutex::new(Processes {
                program: Program::Claude,
                caller: 0,
                live: [None; 2],
                probed_claude_history: false,
            }),
            registry: ClaudeCodeSessionRegistry::new(directory.path().to_owned()),
        });
        let callers =
            LocalCallers::with_peer_observer(inspector.clone(), crate::provider_test_clock());
        let task = tokio::spawn(serve_local_collaboration_api(
            socket,
            api,
            callers,
            shutdown.clone(),
        ));
        Self {
            inspector,
            // Each call can belong to a different run. Do not pool its TCP connection.
            client: reqwest::Client::builder()
                .no_proxy()
                .pool_max_idle_per_host(0)
                .build()
                .unwrap(),
            url: format!("http://{address}{}", McpEndpoint::Session.path()),
            events: fs::File::open(log).unwrap(),
            next_pid: 41,
            shutdown,
            task,
            _directory: directory,
            _subscriber: guard,
        }
    }

    async fn observe(&mut self, program: Program, slot: usize, chat: &str) -> String {
        let pid = {
            let mut processes = self.inspector.processes.lock().unwrap();
            processes.program = program;
            let pid = *processes.live[slot].get_or_insert_with(|| {
                self.next_pid += 1;
                self.next_pid
            });
            processes.caller = pid;
            pid
        };
        let meta = match program {
            Program::Claude => {
                let record =
                    json!({"pid":pid,"sessionId":chat,"procStart":"Thu Jan  1 00:00:59 1970"});
                fs::write(
                    self.inspector
                        .registry
                        .directory()
                        .join(format!("{pid}.json")),
                    record.to_string(),
                )
                .unwrap();
                json!({})
            }
            Program::Codex => json!({"threadId":chat}),
            Program::Antigravity => json!({"antigravity.google/root_conversation_id":chat,
                "antigravity.google/conversation_id":"child"}),
        };
        let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"endpoints_list","arguments":{},"_meta":meta}});
        let response = self
            .client
            .post(&self.url)
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-11-25")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let answer: Value = response.json().await.unwrap();
        // A panic inside the server task could leave the HTTP client waiting.
        assert!(
            !self
                .inspector
                .processes
                .lock()
                .unwrap()
                .probed_claude_history,
            "Claude's current file must be authoritative"
        );
        assert!(
            answer.get("result").is_some() && answer["result"]["isError"] != true,
            "{answer}"
        );
        let mut events = String::new();
        self.events.read_to_string(&mut events).unwrap();
        let line = events
            .lines()
            .find(|line| line.contains("local_caller_observation:"))
            .unwrap();
        assert!(
            line.contains(&format!("caller_pid={pid} "))
                && line.contains(&format!("observed_chat_id={chat:?}")),
            "{line}"
        );
        line.to_owned()
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Call,
    Switch,
    Resume,
    ExitOther,
}

#[derive(Default, Debug)]
struct Reach {
    simultaneous: usize,
    switched_away: usize,
    after_exit: usize,
    alone: usize,
}

async fn replay(
    listener: &mut Listener,
    program: Program,
    steps: &[(usize, Action)],
    reach: &mut Reach,
) {
    // Each replay gets new process identities. Stale registry files remain on disk.
    listener.inspector.processes.lock().unwrap().live = [None; 2];
    let mut current = [None; 2];
    let mut history: [Vec<&str>; 2] = [vec![], vec![]];
    for &(slot, action) in steps {
        let other = 1 - slot;
        let previous = current[slot].unwrap_or("a");
        let retired = matches!(action, Action::ExitOther) && history[other].contains(&previous);
        let chat = match action {
            Action::Call => previous,
            Action::Switch => {
                if previous == "a" {
                    "b"
                } else {
                    "a"
                }
            }
            Action::Resume => current[other].unwrap_or("a"),
            Action::ExitOther => {
                listener.inspector.processes.lock().unwrap().live[other] = None;
                current[other] = None;
                history[other].clear();
                previous
            }
        };
        let line = listener.observe(program, slot, chat).await;
        let simultaneous = current[other] == Some(chat);
        let seen = history[other].contains(&chat);
        let conflict = program == Program::Claude && simultaneous;
        let overlap = program != Program::Claude && seen;
        let pids = |include| {
            if include {
                vec![listener.inspector.processes.lock().unwrap().live[other].unwrap()]
            } else {
                vec![]
            }
        };
        assert_eq!(
            line.contains("ConflictingChatRuns"),
            conflict,
            "{program:?} {steps:?} {line}"
        );
        assert_eq!(line.contains("WouldAllow"), !conflict, "{line}");
        assert!(
            line.contains(&format!("conflicting_live_pids={:?}", pids(conflict))),
            "{line}"
        );
        assert!(
            line.contains(&format!(
                "other_live_runs_seen_for_chat={:?}",
                pids(overlap)
            )),
            "{line}"
        );
        if simultaneous {
            reach.simultaneous += 1
        } else if seen {
            reach.switched_away += 1
        } else if retired {
            reach.after_exit += 1
        } else {
            reach.alone += 1
        }
        current[slot] = Some(chat);
        history[slot].push(chat);
    }
}

#[test]
fn only_current_registry_claims_prove_a_conflict() {
    use hegel::generators::integers;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut listener = runtime.block_on(Listener::start());
    let programs = [Program::Claude, Program::Codex, Program::Antigravity];
    for program in programs {
        runtime.block_on(replay(
            &mut listener,
            program,
            &[
                (0, Action::Call),
                (0, Action::Switch),
                (1, Action::Call),
                (0, Action::Resume),
                (1, Action::Switch),
                (0, Action::Call),
                (0, Action::Resume),
                (0, Action::ExitOther),
            ],
            &mut Reach::default(),
        ));
    }
    let mut counts = programs.map(|_| Reach::default());
    hegel::Hegel::new(|case| {
        let steps: Vec<_> = (0..case.draw(integers::<u8>().min_value(8).max_value(20)))
            .map(|_| {
                let slot = usize::from(case.draw(gs::booleans()));
                let action = match case.draw(integers::<u8>().max_value(3)) {
                    0 => Action::Call,
                    1 => Action::Switch,
                    2 => Action::Resume,
                    _ => Action::ExitOther,
                };
                (slot, action)
            })
            .collect();
        for (program, reach) in programs.into_iter().zip(&mut counts) {
            runtime.block_on(replay(&mut listener, program, &steps, reach));
        }
    })
    .settings(hegel::Settings::new().test_cases(16).seed(Some(0x5e55)))
    .run();
    listener.shutdown.cancel();
    runtime.block_on(listener.task).unwrap().unwrap();
    for (program, reach) in programs.into_iter().zip(counts) {
        eprintln!("{program:?} seed=0x5e55 {reach:?}");
        assert!(
            reach.simultaneous > 0
                && reach.switched_away > 0
                && reach.after_exit > 0
                && reach.alone > 0
        );
    }
}
