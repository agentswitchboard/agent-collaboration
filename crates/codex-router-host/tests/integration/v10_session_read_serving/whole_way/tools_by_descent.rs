//! Who is offered which set of the Router's tools, with the installed programs. A session of a
//! Router has the session set alone; every chat of a person keeps the plain set.
//!
//! The Host knows a session of a Router by the name of the program above it. Where that counts,
//! the test runs itself again as a program with the name `codex-router`.

use std::{
    os::unix::fs::PermissionsExt as _,
    path::Path,
    process::{ExitStatus, Stdio},
};

use codex_router_host::ExternalProviderLaunchBinding;
use codex_router_test_support::stand_in_model::{HELPER_TASK, LIST_CODEX_TOOLS, TOOL_RAN};
use collaboration_client::{
    CollaborationClient, ConversationClient, ConversationLoadInput, ConversationOperationResult,
};
use collaboration_protocol::{
    ConversationCloseRequest, ConversationOperationReconcileRequest, ConversationOperationSnapshot,
    ConversationOperationWaitRequest, ConversationReopenRequest, OperationId,
    ProviderReconciliationState, RouterAccess, SessionRef,
};
use futures_util::{SinkExt as _, StreamExt as _};
use interactive_session_token_file::InteractiveSessionTokenFiles;
use serde_json::{Value, json};
use switchboard_harness_baseline::RouterTools;
use tokio::process::Command;
use tokio_tungstenite::{client_async, tungstenite::Message};

use super::{
    LEAD, PlainSet, STEP, Started, WholeWay, call, declared, installed, private_directory, text,
};

const RUNS_AS_A_ROUTER: &str = "TOOLS_BY_DESCENT_RUNS_AS_A_ROUTER";
const PLAIN: [&str; 3] = [
    "agent-router-coordination",
    "agent-router-session",
    "agent-router-workspace",
];
const PERSONS_OWN: &str = "persons-own";
/// The session set and the server that the person has besides ours.
const OWN_AND_SESSION: [&str; 4] = [
    PERSONS_OWN,
    "router-coordination",
    "router-session",
    "router-workspace",
];

/// Antigravity as the Host starts it: on the person's own folder, with the data folder of an account
/// of the Router. The Host gives it a cleared environment, so a script in its place adds the
/// stand-in for the model and becomes the installed program.
pub(super) async fn antigravity_binding(
    router_root: &Path,
    home: &Path,
    work: &Path,
    router: &str,
    model: &str,
) -> ExternalProviderLaunchBinding {
    let persons = private_directory(&home.join(".gemini"));
    let config = private_directory(&persons.join("config"));
    // An older data folder has been taken over before.
    std::fs::write(config.join(".migrated"), "").expect("the mark of Antigravity");
    let mut servers: serde_json::Map<_, _> = RouterTools::ALL
        .into_iter()
        .map(|tools| {
            let path = tools.session_server().trim_start_matches("router-");
            let server = json!({"url": format!("{router}/mcp/{path}")});
            (tools.plain_server().to_owned(), server)
        })
        .collect();
    let own = json!({"url": format!("{model}/the-persons-own")});
    servers.insert(PERSONS_OWN.to_owned(), own);
    std::fs::write(
        config.join("mcp_config.json"),
        json!({"mcpServers": servers}).to_string(),
    )
    .expect("the person's servers");
    let settings = json!({
        "modelProvider": "gemini",
        "trustedWorkspaces": [work],
        "permissions": {"allow": ["read_url(*)", "mcp(agent-router-session/endpoints_list)",
            "mcp(persons-own/endpoints_list)"]},
    });
    let base = home.parent().expect("the folder of this run");
    let account = private_directory(&router_root.join("fixture-profile")).join(".gemini");
    for data in [&persons, &private_directory(&account)] {
        let data = private_directory(&data.join("antigravity-cli"));
        std::fs::write(data.join("settings.json"), settings.to_string()).expect("settings");
    }
    let data = account.join("antigravity-cli");
    let data = data
        .strip_prefix(base)
        .expect("below the folder of this run");
    let arguments = [
        "acp",
        "--process-per-session",
        "--gemini-dir",
        &text(&persons),
        "--app-data-dir",
        &format!("../../{}", text(data)),
        "--disable-telemetry",
    ];
    let program = base.join("agy");
    let environment: String = antigravity_surroundings(home, model)
        .iter()
        .map(|(name, value)| format!("export {name}='{value}'\n"))
        .collect();
    let agy = text(&installed("agy"));
    std::fs::write(
        &program,
        format!("#!/bin/sh\n{environment}exec '{agy}' \"$@\"\n"),
    )
    .expect("the script");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700))
        .expect("the script runs");
    let mut binding =
        ExternalProviderLaunchBinding::antigravity(program, arguments.map(str::to_owned).to_vec())
            .expect("Antigravity binding");
    let account = uuid::Uuid::from_u128(0x019f_0000_0000_7000_8000_0000_0000_0324);
    binding
        .register_fixture_profile(router_root, account)
        .await
        .expect("an account");
    binding
}

fn antigravity_surroundings(home: &Path, model: &str) -> Vec<(String, String)> {
    let own = [
        ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1"),
        ("AGY_CLI_DISABLE_AUTO_UPDATE", "1"),
        ("GEMINI_API_KEY", "stand-in-key"),
        ("GOOGLE_GEMINI_BASE_URL", model),
    ];
    let mut surroundings = super::surroundings(home);
    surroundings.extend(own.map(|(name, value)| (name.to_owned(), value.to_owned())));
    surroundings
}

/// Whether this process has the name of the Router. If not, it runs `test` again in one that
/// has, and the caller is done.
async fn runs_as_a_router(test: &str) -> bool {
    if std::env::var_os(RUNS_AS_A_ROUTER).is_some() {
        // Why a caller stayed unknown stands in the listener's log, and only there.
        tracing_subscriber::fmt()
            .with_env_filter("collaboration_mcp=debug")
            .with_ansi(false)
            .with_writer(std::io::stderr)
            .init();
        return true;
    }
    let folder = tempfile::tempdir().expect("folder");
    let (router, finished) = (
        folder.path().join("codex-router"),
        folder.path().join("finished"),
    );
    std::fs::hard_link(std::env::current_exe().expect("own file"), &router).expect("a link");
    let module = module_path!().split_once("::").expect("crate").1;
    let ended = Command::new(router)
        .args([&format!("{module}::{test}"), "--exact", "--ignored"])
        .arg("--nocapture")
        .env(RUNS_AS_A_ROUTER, &finished)
        .kill_on_drop(true)
        .status()
        .await
        .expect("this test runs again");
    assert!(ended.success(), "{test} as a Router: {ended}");
    assert!(finished.exists(), "{test} did not run");
    false
}

/// Told by the run that has the name of the Router, when it has come to its end.
fn finished() {
    let mark = std::env::var_os(RUNS_AS_A_ROUTER).expect("the mark's place");
    std::fs::write(mark, "").expect("the mark");
}

fn of_antigravity(server: &str, tool: &str) -> Value {
    json!({"tool": "call_mcp_tool",
        "input": {"ServerName": server, "ToolName": tool, "Arguments": {}}})
}

/// The servers of the offered tools, in order. Antigravity adds eight signs to the name of a server
/// that a session brings a second time; without them a server that is offered twice stands here twice.
fn servers(offered: &[String]) -> Vec<&str> {
    let names = offered.iter().filter_map(|tool| {
        let (server, _) = tool.strip_prefix("mcp__")?.split_once("__")?;
        Some(server)
    });
    let names: std::collections::BTreeSet<_> = names.collect();
    let mut names: Vec<_> = names.into_iter().map(without_signs).collect();
    names.sort_unstable();
    names
}

fn without_signs(server: &str) -> &str {
    match server.rsplit_once('_') {
        Some((name, signs))
            if signs.len() == 8 && signs.bytes().all(|sign| sign.is_ascii_hexdigit()) =>
        {
            name
        }
        _ => server,
    }
}

impl WholeWay {
    async fn reconcile(&self, operation_id: OperationId) -> ConversationOperationSnapshot {
        CollaborationClient::connect(&self.service, "tools-by-descent", "1")
            .await
            .expect("the Host")
            .reconcile_provider_conversation_operation(ConversationOperationReconcileRequest {
                operation_id,
            })
            .await
            .expect("reconcile")
    }

    /// Closes the session, opens it again and lets the program load it from its own files.
    async fn load_again(&self, target: &SessionRef) {
        let root = self.service.parent().expect("the Router's folder");
        let token = InteractiveSessionTokenFiles::new(root)
            .read(LEAD)
            .expect("the Lead's token file")
            .expect("the Lead's token");
        let client = CollaborationClient::connect(&self.service, "tools-by-descent", "1")
            .await
            .expect("the Host")
            .with_bearer_token(token);
        let (closed, reopened) = (OperationId::generate(), OperationId::generate());
        client
            .close_provider_conversation(ConversationCloseRequest {
                operation_id: closed.clone(),
                target: target.clone(),
                generation: None,
                requested_by: self.lead.clone().into(),
                approver: self.lead.clone().into(),
            })
            .await
            .expect("close");
        settled(&client, closed).await;
        client
            .reopen_provider_conversation(ConversationReopenRequest {
                operation_id: reopened.clone(),
                target: target.clone(),
                generation: None,
                requested_by: self.lead.clone().into(),
                approver: self.lead.clone().into(),
            })
            .await
            .expect("reopen");
        settled(&client, reopened).await;
        let load = async {
            ConversationClient::connect(&self.access, &target.endpoint)
                .await
                .expect("endpoint is served")
                .load(
                    ConversationLoadInput {
                        operation_id: Some(OperationId::generate()),
                        target: target.clone(),
                        generation: None,
                        working_directory: self.work.clone(),
                        requested_by: self.lead.clone().into(),
                        approver: None,
                        access: RouterAccess::WorkspaceWrite,
                    },
                    STEP,
                )
                .await
        };
        let loaded = self.guard.during(load).await;
        assert!(
            matches!(loaded, Ok(ConversationOperationResult::Completed { .. })),
            "{loaded:?}"
        );
    }

    /// A chat that a person opens: `command` runs in a shell of theirs and has one turn, in
    /// which the model calls `calls`.
    async fn persons_chat(
        &self,
        command: &str,
        surroundings: Vec<(String, String)>,
        calls: Vec<Value>,
    ) -> ExitStatus {
        self.model.plan(calls);
        let shell = Command::new("/bin/zsh")
            .args(["-f", "-c", &format!("{command}; exit $?")])
            .env_clear()
            .envs(surroundings)
            .current_dir(&self.work)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .status();
        let ended = router_clock::timeout(self.clock.as_ref(), STEP, shell);
        let ended = self.guard.during(ended).await;
        ended
            .unwrap_or_else(|_| panic!("{command} does not end"))
            .expect("a shell")
    }
}

async fn settled(client: &CollaborationClient, operation_id: OperationId) {
    let settled = client
        .wait_for_provider_conversation_operation(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: 60_u32.try_into().expect("seconds"),
        })
        .await
        .expect("the operation settles");
    let operation = serde_json::to_value(&settled).expect("the operation");
    assert!(
        !operation.to_string().contains("\"failed\""),
        "{operation:#}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires installed Antigravity, Claude and Codex, signed CODEX_ROUTER_BINARY and WHOLE_WAY_OUTPUT"]
async fn an_antigravity_session_of_a_router_has_the_session_set_alone() {
    if !runs_as_a_router("an_antigravity_session_of_a_router_has_the_session_set_alone").await {
        return;
    }
    let bridge = declared("CODEX_ROUTER_BINARY");
    let started = Started::ClaudeAndAntigravity;
    let way = WholeWay::start_with(PlainSet::LeftOut, bridge, started).await;
    let session = way.create("antigravity").await;

    let helper = json!({"tool": "invoke_subagent", "input": {
        "TypeName": "self", "Role": "Helper One", "Prompt": HELPER_TASK}});
    let calls = vec![
        of_antigravity("router-session", "endpoints_list"),
        of_antigravity(PERSONS_OWN, "endpoints_list"),
        helper,
    ];
    let turn = way.turn("antigravity", &session, calls).await;
    assert_eq!(servers(&way.model.offered()), OWN_AND_SESSION, "a new one");
    assert!(
        turn.results[0].contains("antigravity-local"),
        "{:?}",
        turn.results
    );
    assert!(turn.results[1].contains(TOOL_RAN), "{:?}", turn.results);
    let of_helper = way.model.offered_to_helper();
    assert_eq!(servers(&of_helper), OWN_AND_SESSION, "its helper");

    way.load_again(&session).await;
    let calls = vec![of_antigravity("router-session", "endpoints_list")];
    let turn = way.turn("antigravity", &session, calls).await;
    assert_eq!(
        servers(&way.model.offered()),
        OWN_AND_SESSION,
        "loaded again"
    );
    assert!(turn.results[0].contains("antigravity-local"));
    way.stop().await;
    finished();
}

/// Each session has its own process below the one that the Host started. When that process ends, the
/// others go on, and the Host has to notice it by the answer to the next prompt.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires installed Antigravity, Claude and Codex, signed CODEX_ROUTER_BINARY and WHOLE_WAY_OUTPUT"]
async fn an_antigravity_session_whose_process_has_ended_can_be_loaded_again() {
    let bridge = declared("CODEX_ROUTER_BINARY");
    let started = Started::ClaudeAndAntigravity;
    let way = WholeWay::start_with(PlainSet::LeftOut, bridge, started).await;
    let lost = way.create("antigravity").await;
    let of_lost = session_processes().await;
    let other = way.create("antigravity").await;
    let [process] = of_lost[..] else {
        panic!("one process for one session: {of_lost:?}");
    };
    assert_eq!(session_processes().await.len(), 2, "one for each session");

    let killed = Command::new("/bin/kill")
        .args(["-9", &process.to_string()])
        .status()
        .await
        .expect("kill");
    assert!(killed.success());
    // agy refuses the prompt, or it says that the process ended while it worked on it. In the
    // second case nobody knows what was done, and the Host asks to settle that first.
    let met = OperationId::generate();
    let refused = way.prompt("antigravity", &lost, met.clone()).await;
    assert!(
        !matches!(refused, Ok(ConversationOperationResult::Completed { .. })),
        "{refused:?}"
    );
    let settled = way.reconcile(met).await;
    assert_ne!(
        settled.reconciliation,
        ProviderReconciliationState::Unresolved,
        "{refused:?}; {settled:?}"
    );
    way.turn("antigravity", &other, Vec::new()).await;

    way.load(&lost).await;
    way.turn("antigravity", &lost, Vec::new()).await;
    way.stop().await;
}

/// The processes of `agy` below this one that serve one session each.
async fn session_processes() -> Vec<u32> {
    let listed = Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,command="])
        .output()
        .await
        .expect("ps");
    let listed = String::from_utf8_lossy(&listed.stdout);
    let rows: Vec<(u32, u32, &str)> = listed
        .lines()
        .filter_map(|line| {
            let (process, rest) = line.trim_start().split_once(' ')?;
            let (parent, command) = rest.trim_start().split_once(' ')?;
            Some((process.parse().ok()?, parent.parse().ok()?, command))
        })
        .collect();
    let host = std::process::id();
    rows.iter()
        .filter(|(_, front, command)| {
            command.contains("acp --worker")
                && rows
                    .iter()
                    .any(|(process, parent, _)| process == front && *parent == host)
        })
        .map(|(process, ..)| *process)
        .collect()
}

/// The person's chat runs in the Codex server that a Router starts and all chats share.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires installed Claude and Codex, signed CODEX_ROUTER_BINARY and WHOLE_WAY_OUTPUT"]
async fn a_persons_codex_chat_in_the_shared_server_keeps_the_plain_set() {
    if !runs_as_a_router("a_persons_codex_chat_in_the_shared_server_keeps_the_plain_set").await {
        return;
    }
    let way = WholeWay::start(PlainSet::LeftOut).await;
    way.model.plan(vec![
        json!({"script": LIST_CODEX_TOOLS}),
        call("codex", "agent-router-session", "endpoints_list", json!({})),
    ]);
    // As `codex --remote` does it.
    let socket = tokio::net::UnixStream::connect(way.service.join("codex-native.sock"))
        .await
        .expect("the Host's socket for Codex");
    let (mut socket, _) = client_async("ws://localhost/rpc", socket)
        .await
        .expect("Codex's protocol");

    let chat = async {
        let mut thread = Value::Null;
        for (id, method, mut params) in [
            (
                1,
                "initialize",
                json!({"clientInfo": {"name": "a-person", "version": "1"},
                    "capabilities": {"experimentalApi": true}}),
            ),
            (
                2,
                "thread/start",
                json!({"cwd": way.work, "approvalPolicy": "on-request", "sandbox": "read-only"}),
            ),
            (
                3,
                "turn/start",
                json!({"input": [{"type": "text", "text": "go"}]}),
            ),
        ] {
            if method == "turn/start" {
                params["threadId"] = thread.clone();
            }
            let request = json!({"id": id, "method": method, "params": params});
            socket
                .send(Message::text(request.to_string()))
                .await
                .unwrap();
            loop {
                let message = socket.next().await.expect("Codex answers").unwrap();
                let Ok(message) = serde_json::from_str::<Value>(message.to_text().unwrap()) else {
                    continue;
                };
                if message["id"] == id && message["method"].is_null() {
                    assert!(message["error"].is_null(), "{method}: {message}");
                    if method == "thread/start" {
                        thread = message["result"]["thread"]["id"].clone();
                    }
                    if method != "turn/start" {
                        break;
                    }
                } else if message["method"] == "turn/completed" {
                    break;
                }
            }
            if method == "initialize" {
                let ready = json!({"method": "initialized"}).to_string();
                socket.send(Message::text(ready)).await.unwrap();
            }
        }
    };
    let chat = router_clock::timeout(way.clock.as_ref(), STEP, chat);
    way.guard.during(chat).await.expect("the turn ends");

    assert_eq!(way.model.offered_servers(), PLAIN);
    let results = way.model.results();
    assert!(results[1].contains("claude-local"), "{results:?}");
    way.stop().await;
    finished();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires installed Antigravity, Claude and Codex, signed CODEX_ROUTER_BINARY and WHOLE_WAY_OUTPUT"]
async fn chats_that_a_person_opens_in_a_terminal_keep_the_plain_set() {
    let bridge = declared("CODEX_ROUTER_BINARY");
    let started = Started::ClaudeAndAntigravity;
    let way = WholeWay::start_with(PlainSet::LeftOut, bridge, started).await;
    let model = way.model.origin();
    let list = |program| {
        vec![call(
            program,
            "agent-router-session",
            "endpoints_list",
            json!({}),
        )]
    };

    let mut claude = super::surroundings(&way.home);
    for (name, value) in [
        ("ANTHROPIC_BASE_URL", model.as_str()),
        ("ANTHROPIC_AUTH_TOKEN", "stand-in-key"),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
        ("ENABLE_TOOL_SEARCH", "false"),
    ] {
        claude.push((name.to_owned(), value.to_owned()));
    }
    let command = "claude -p go --allowedTools mcp__agent-router-session__endpoints_list";
    let ended = way.persons_chat(command, claude, list("claude")).await;
    assert!(ended.success(), "claude: {ended}");
    has_the_plain_set(&way, "claude", 0);

    let mut calls = vec![json!({"script": LIST_CODEX_TOOLS})];
    calls.extend(list("codex"));
    let command = "codex exec --skip-git-repo-check go";
    let ended = way
        .persons_chat(command, super::surroundings(&way.home), calls)
        .await;
    assert!(ended.success(), "codex: {ended}");
    has_the_plain_set(&way, "codex", 1);

    // By itself, and with the server that its chats share.
    let antigravity = antigravity_surroundings(&way.home, &model);
    for command in ["agy --no-server -p go", "agy -p go"] {
        let calls = vec![of_antigravity("agent-router-session", "endpoints_list")];
        let ended = way.persons_chat(command, antigravity.clone(), calls).await;
        assert!(ended.success(), "{command}: {ended}");
        has_the_plain_set(&way, command, 0);
    }
    let stop = "agy server stop";
    way.persons_chat(stop, antigravity, Vec::new()).await;
    way.stop().await;
}

fn has_the_plain_set(way: &WholeWay, program: &str, call: usize) {
    let offered = way.model.offered_servers();
    let others: Vec<_> = offered
        .iter()
        .filter(|server| *server != PERSONS_OWN)
        .collect();
    assert_eq!(others, PLAIN.iter().collect::<Vec<_>>(), "{program}");
    let results = way.model.results();
    assert!(
        results
            .get(call)
            .is_some_and(|result| result.contains("claude-local")),
        "{program}: {results:?}"
    );
}
