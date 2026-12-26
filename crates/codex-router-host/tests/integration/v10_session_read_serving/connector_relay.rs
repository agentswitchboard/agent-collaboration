//! A session's program calls the workspace's connectors through a real Host: real HTTP and its
//! own bearer on this side, stand-ins for sign-in and the Portal on loopback TLS on the other.

use super::{
    seeded_session::{SeedWorkspaceBinding, seed_registered_session},
    stack::{
        FixtureSessionKey, central_with_ticket_key, enroll_mac, loopback_link,
        message_system_fixture, private_directory,
    },
};
use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, HostConnectorServersFixture,
    MessageSystemTestStart,
};
use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody, session_secret_sealer::SessionSecretSealer,
};
use collaboration_central_conformance::{
    session_link_scenarios::SESSION_WORKSPACE, signin_fixtures::OWNER,
};
use collaboration_central_tokio::test_support::MachineLinkFixture;
use collaboration_protocol::{ProviderIdentity, SessionRef};
use outbound_tls_peer_test_support::{
    LocalTlsPeer, PeerIdentity, PeerKeyExchange, PeerReply, PeerRequest, TlsPeerConfig,
};
use router_clock::{ManualClock, RuntimeClock as _};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, AtomicUsize, Ordering},
    },
    time::Duration,
};
use switchboard_credentials_store::{CredentialsStore, StoredEnrollmentRowMetadata};
use switchboard_message_system::test_support::EPOCH;
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationState, ProviderSessionEnding,
};
use switchboard_ticket_authority::LocalOwnerProofAuthority;
use tokio::sync::mpsc;

const OTHER_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000c002";
const CANARY: &str = "portal-token-canary";
const RESPONSE: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[],"later":{"a":1}}}"#;

/// A program's open answer.
type Program = reqwest::Response;
/// The Portal's side of one waiting call.
type Waiting = mpsc::UnboundedSender<axum::body::Bytes>;

/// Sign-in and the Portal in one stand-in. Every token it gives names its workspace.
struct StandIns {
    peer: LocalTlsPeer,
    identity: PeerIdentity,
    minted: Arc<AtomicUsize>,
    waiting: Mutex<mpsc::UnboundedReceiver<Waiting>>,
}

impl StandIns {
    async fn start() -> Self {
        let identity = PeerIdentity::generate().expect("certificate");
        let config = TlsPeerConfig::http1(PeerKeyExchange::HybridOrX25519, identity.clone());
        let minted = Arc::new(AtomicUsize::new(0));
        let port = Arc::new(AtomicU16::new(0));
        let (waits, waiting) = mpsc::unbounded_channel();
        let (count, own_port) = (minted.clone(), port.clone());
        let peer = LocalTlsPeer::start(
            config,
            Arc::new(move |request: &PeerRequest| {
                if request.path_and_query.starts_with("/api/") {
                    let number = count.fetch_add(1, Ordering::SeqCst) + 1;
                    let workspace = request.path_and_query.split('/').nth(6).expect("workspace");
                    let portal = own_port.load(Ordering::SeqCst);
                    return PeerReply::json(
                        json!({
                            "token": format!("{CANARY}-{workspace}-{number}"),
                            "expiresAt": EPOCH.parse::<chrono::DateTime<chrono::Utc>>().expect("epoch").timestamp() + 300,
                            "portalUrl": format!("https://127.0.0.1:{portal}/workspaces/{workspace}/mcp"),
                        })
                        .to_string(),
                    );
                }
                let body: Value = serde_json::from_slice(&request.body).expect("MCP body");
                match body["params"]["arguments"]["name"].as_str() {
                    Some("tracker__wait") => {
                        let (writer, reply) = PeerReply::event_stream();
                        waits.send(writer).expect("test runs");
                        reply
                    }
                    Some("tracker__gone") => PeerReply::server_sent_events(""),
                    _ => PeerReply::json(RESPONSE),
                }
            }),
        )
        .await
        .expect("stand-in");
        let url: reqwest::Url = peer.https_url("/").parse().expect("stand-in URL");
        port.store(url.port().expect("port"), Ordering::SeqCst);
        Self {
            peer,
            identity,
            minted,
            waiting: Mutex::new(waiting),
        }
    }

    async fn next_waiting(&self) -> Waiting {
        std::future::poll_fn(|context| self.waiting.lock().expect("waiting").poll_recv(context))
            .await
            .expect("a waiting call")
    }

    /// The calls the Portal got, without the Router's own reading of the list.
    fn calls(&self) -> Vec<PeerRequest> {
        self.peer
            .drain_requests()
            .into_iter()
            .filter(|request| {
                request
                    .headers
                    .get("mcp-method")
                    .is_some_and(|m| m == "tools/call")
            })
            .collect()
    }
}

struct Journey {
    central: MachineLinkFixture,
    clock: Arc<ManualClock>,
    runtime: CollaborationRuntime,
    stand_ins: StandIns,
    /// One session in each of two workspaces.
    sessions: [SessionRef; 2],
    base: String,
    http: reqwest::Client,
    root: PathBuf,
    dir: tempfile::TempDir,
}

impl Journey {
    async fn start(accounts_on: bool) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
        let central = central_with_ticket_key(clock.clone()).await;
        let stand_ins = StandIns::start().await;
        let dir = tempfile::Builder::new()
            .prefix("cr-")
            .tempdir_in("/tmp")
            .expect("short sockets");
        let owner = Some(OWNER.parse().expect("owner"));
        let (enrolled, machine) = enroll_mac(&central, dir.path(), clock.clone(), owner).await;
        let root = enrolled.root().to_owned();
        let collaboration = private_directory(&root.join("c"));
        let service =
            collaboration_runtime::load_service_identity(&collaboration).expect("service");
        let custody = KeychainDataKeyCustody::with_keychain(
            root.join("secrets"),
            Arc::new(FixtureSessionKey),
        );
        let mut sessions = Vec::new();
        for (name, workspace) in [("first", SESSION_WORKSPACE), ("second", OTHER_WORKSPACE)] {
            let mut credentials =
                CredentialsStore::open_in_directory_with_clock(&root, clock.as_ref())
                    .await
                    .expect("credentials");
            let StoredEnrollmentRowMetadata::Active {
                organization_id,
                enrollment_id,
                ..
            } = credentials
                .read_enrollment_metadata(&machine)
                .await
                .expect("enrollment")
            else {
                panic!("the fixture Mac is enrolled")
            };
            let binding = SeedWorkspaceBinding {
                credentials,
                attachment: ProviderRegistrationAttachment {
                    machine_id: machine.clone(),
                    organization_id: organization_id.parse().expect("organization"),
                    enrollment_id: enrollment_id.parse().expect("enrollment"),
                    workspace_id: workspace.parse().expect("workspace"),
                },
                sealer: SessionSecretSealer::load(&custody)
                    .await
                    .expect("session key"),
            };
            let human = message_board::HumanId::try_from(OWNER.to_owned()).expect("human");
            sessions.push(
                seed_registered_session(
                    &collaboration,
                    &service,
                    name,
                    Some(binding),
                    ProviderIdentity::Human { human_id: human },
                    clock.clone(),
                )
                .await
                .expect("session"),
            );
        }
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|reserved| reserved.local_addr())
            .expect("MCP port");
        let proofs =
            LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw()).expect("proofs");
        let inputs = CollaborationRuntimeInputs {
            directory: collaboration,
            codex_home: root.join("codex"),
            backend_socket: dir.path().join("b.sock"),
            mcp_bind: port,
            native_schema: None,
            peer_registry_directory: Some(root.join("peers")),
            remote_control_server_name: None,
            owner_human_id: None,
            mcp_stdio_bridge: None,
        };
        let start = MessageSystemTestStart {
            router_root: root.clone(),
            message_system: message_system_fixture(
                Arc::new(enrolled),
                loopback_link(&central),
                clock.clone(),
            )
            .with_connector_servers(HostConnectorServersFixture {
                certificate_pem: stand_ins.identity.certificate_pem(),
                sign_in_origin: stand_ins.peer.https_url("/"),
            }),
            local_owner_proofs: proofs.verifier(),
            tailscale: None,
            session_key_custody: Some(custody),
        };
        let runtime = if accounts_on {
            CollaborationRuntime::start_authenticated_account_fixture(inputs, start, clock.clone())
                .await
        } else {
            CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
                inputs,
                Vec::new(),
                start,
                clock.clone(),
            )
            .await
        }
        .expect("Host");
        Self {
            central,
            clock,
            runtime,
            stand_ins,
            sessions: sessions.try_into().expect("two sessions"),
            base: format!("http://{port}/mcp"),
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("client"),
            root,
            dir,
        }
    }

    fn bearer(&self, session: usize) -> String {
        self.runtime
            .session_bearer_for_test(&self.sessions[session])
            .expect("session bearer")
    }

    async fn post(&self, endpoint: &str, bearer: Option<&str>, message: &Value) -> Program {
        let mut request = self
            .http
            .post(format!("{}/{endpoint}", self.base))
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .body(message.to_string());
        if let Some(bearer) = bearer {
            request = request.bearer_auth(bearer);
        }
        request.send().await.expect("the Host answers")
    }

    async fn call(&self, bearer: &str, id: u32, tool: &str) -> Program {
        self.post("connectors", Some(bearer), &call(id, tool)).await
    }

    /// Stops everything and returns the folder, which still holds what the Host stored.
    async fn stop(self) -> tempfile::TempDir {
        self.runtime.shutdown().await.expect("stop Host");
        self.central.close().await.expect("stop Central");
        self.dir
    }
}

fn call(id: u32, tool: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {
            "name": "call_tool",
            "arguments": { "name": tool, "arguments": {} },
            "_meta": { "progressToken": format!("p{id}") },
        },
    })
}

fn list(id: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/list" })
}

/// The next message of a program's event stream; `None` at its end.
async fn next_message(program: &mut Program) -> Option<Value> {
    let mut held = Vec::new();
    while !held.ends_with(b"\n\n") {
        held.extend_from_slice(&program.chunk().await.expect("stream")?);
    }
    let text = String::from_utf8(held).expect("text");
    let data = text.lines().find_map(|line| line.strip_prefix("data: "));
    Some(serde_json::from_str(data.expect("one event")).expect("JSON"))
}

async fn only_message(mut program: Program) -> Value {
    let message = next_message(&mut program).await.expect("an answer");
    assert!(next_message(&mut program).await.is_none());
    message
}

fn event(message: &str) -> axum::body::Bytes {
    format!("data: {message}\n\n").into()
}

const PROGRESS: &str = r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":1,"progress":60,"message":"Waiting for approval (3600s)"}}"#;

#[tokio::test]
async fn two_sessions_reach_only_their_own_workspace_and_no_token_leaves_the_router() {
    let logs = CapturedLogs::install();
    let journey = Journey::start(true).await;
    let bearers = [journey.bearer(0), journey.bearer(1)];

    let answers = tokio::join!(
        journey.call(&bearers[0], 1, "tracker__add"),
        journey.call(&bearers[1], 2, "tracker__add"),
    );
    let answers = [only_message(answers.0).await, only_message(answers.1).await];

    for (answer, id) in answers.iter().zip([1, 2]) {
        assert_eq!(
            answer,
            &json!({ "jsonrpc": "2.0", "id": id, "result": { "content": [], "later": { "a": 1 } } })
        );
    }
    let (asked, sent): (Vec<_>, Vec<_>) = journey
        .stand_ins
        .peer
        .drain_requests()
        .into_iter()
        .partition(|request| request.path_and_query.starts_with("/api/"));
    let mut secrets = vec![CANARY.to_owned()];
    secrets.extend(bearers.iter().cloned());
    for request in &asked {
        let authorization = request.headers["authorization"].to_str().expect("text");
        let token = authorization.strip_prefix("Bearer ").expect("a bearer");
        secrets.push(token.to_owned());
    }
    let calls: Vec<_> = sent
        .into_iter()
        .filter(|request| request.headers["mcp-method"] == "tools/call")
        .collect();
    assert_eq!((asked.len(), calls.len()), (2, 2));
    for sent in &calls {
        let workspace = sent.path_and_query.split('/').nth(2).expect("workspace");
        let authorization = sent.headers["authorization"].to_str().expect("text");
        assert!(authorization.starts_with(&format!("Bearer {CANARY}-{workspace}-")));
        assert_eq!(sent.path_and_query, format!("/workspaces/{workspace}/mcp"));
    }

    // Nothing the Router wrote holds a token: not its log, not a stored row.
    let root = journey.root.clone();
    let _kept = journey.stop().await;
    let mut searched = 0;
    let mut folders = vec![root];
    let mut texts = vec![("log".to_owned(), logs.take())];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("folder").flatten() {
            let kind = entry.file_type().expect("kind");
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file() {
                texts.push((
                    entry.path().display().to_string(),
                    std::fs::read(entry.path()).expect("file"),
                ));
            }
        }
    }
    for (name, text) in &texts {
        searched += 1;
        let holds = |secret: &str| {
            text.windows(secret.len())
                .any(|part| part == secret.as_bytes())
        };
        for (kind, secret) in secrets.iter().enumerate() {
            assert!(!holds(secret), "{name} holds secret {kind}");
        }
    }
    assert!(searched > 3, "the search found the stores");
}

#[tokio::test]
async fn a_list_is_answered_before_the_session_has_an_id_and_with_nobody_asked() {
    let journey = Journey::start(true).await;
    let unbound = journey
        .runtime
        .unbound_bearer_for_test(journey.sessions[0].endpoint.clone())
        .expect("unbound bearer");

    let initialized = journey
        .post(
            "connectors",
            Some(&unbound),
            &json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": { "name": "stand-in", "version": "1" },
            } }),
        )
        .await;
    let initialized: Value =
        serde_json::from_str(&initialized.text().await.expect("text")).expect("JSON");
    let capabilities = &initialized["result"]["capabilities"];
    assert!(capabilities["tools"].is_object(), "{initialized}");
    assert!(capabilities["prompts"].is_null() && capabilities["resources"].is_null());

    let listed = journey.post("connectors", Some(&unbound), &list("l")).await;
    let listed: Value = serde_json::from_str(&listed.text().await.expect("text")).expect("JSON");
    let names: Vec<_> = listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().expect("name"))
        .collect();
    assert_eq!(names, ["search_tools", "describe_tool", "call_tool"]);
    assert!(journey.stand_ins.peer.drain_requests().is_empty());
    journey.stop().await;
}

#[tokio::test]
async fn an_mcp_client_library_connects_lists_and_calls() {
    use rmcp::{
        ServiceExt as _,
        model::CallToolRequestParams,
        transport::{
            StreamableHttpClientTransport,
            streamable_http_client::StreamableHttpClientTransportConfig,
        },
    };
    let journey = Journey::start(true).await;
    let config =
        StreamableHttpClientTransportConfig::with_uri(format!("{}/connectors", journey.base))
            .auth_header(journey.bearer(0));
    let client =
        ().serve(StreamableHttpClientTransport::from_config(config))
            .await
            .expect("connected");

    let tools = client.list_all_tools().await.expect("tools");
    assert_eq!(tools.len(), 3);
    let arguments = json!({ "name": "tracker__add", "arguments": {} });
    let result = client
        .call_tool(
            CallToolRequestParams::new("call_tool")
                .with_arguments(arguments.as_object().expect("object").clone()),
        )
        .await
        .expect("called");
    assert_ne!(result.is_error, Some(true));
    assert_eq!(journey.stand_ins.calls().len(), 1);
    client.cancel().await.expect("closed");
    journey.stop().await;
}

#[tokio::test]
async fn a_call_waits_an_hour_with_progress_and_a_closed_or_cancelled_one_ends_at_the_portal() {
    let journey = Journey::start(true).await;
    let bearer = journey.bearer(0);

    // The program closes its request.
    let program = journey.call(&bearer, 8, "tracker__wait").await;
    let portal = journey.stand_ins.next_waiting().await;
    drop(program);
    portal.closed().await;

    // The program keeps it open and says that it gives it up.
    let mut program = journey.call(&bearer, 9, "tracker__wait").await;
    let portal = journey.stand_ins.next_waiting().await;
    let cancelled = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 9 } });
    let accepted = journey.post("connectors", Some(&bearer), &cancelled).await;
    assert_eq!(accepted.status(), 202);
    portal.closed().await;
    assert!(next_message(&mut program).await.is_none());

    // An hour passes. It comes last, because the fixture enrollment does not outlive it.
    let mut program = journey.call(&bearer, 7, "tracker__wait").await;
    let portal = journey.stand_ins.next_waiting().await;
    journey
        .clock
        .advance(Duration::from_secs(3600))
        .expect("an hour");
    portal.send(event(PROGRESS)).expect("still open");
    let progress = next_message(&mut program).await.expect("progress");
    assert_eq!(progress["params"]["progressToken"], "p7");
    assert_eq!(
        progress["params"]["message"],
        "Waiting for approval (3600s)"
    );
    portal.send(event(RESPONSE)).expect("still open");
    assert_eq!(only_message(program).await["id"], 7);
    journey.stop().await;
}

#[tokio::test]
async fn sixty_four_and_more_waiting_calls_take_no_place_from_the_other_endpoints() {
    let journey = Journey::start(true).await;
    let bearer = journey.bearer(0);
    let mut programs = Vec::new();
    let mut portals = Vec::new();
    for id in 0..70 {
        programs.push(journey.call(&bearer, id, "tracker__wait").await);
        portals.push(journey.stand_ins.next_waiting().await);
    }
    assert_eq!(journey.stand_ins.minted.load(Ordering::SeqCst), 1);

    for endpoint in ["session", "coordination", "workspace"] {
        let answer = journey.post(endpoint, Some(&bearer), &list("l")).await;
        let answer: Value =
            serde_json::from_str(&answer.text().await.expect("text")).expect("JSON");
        assert!(answer["result"]["tools"].is_array(), "{endpoint}: {answer}");
    }

    for portal in &portals {
        portal.send(event(RESPONSE)).expect("still open");
    }
    for (id, program) in programs.into_iter().enumerate() {
        assert_eq!(only_message(program).await["id"], id);
    }
    journey.stop().await;
}

#[tokio::test]
async fn a_lost_answer_is_not_asked_for_again_and_a_stopping_router_ends_its_calls() {
    let journey = Journey::start(true).await;
    let bearer = journey.bearer(0);

    let answer = only_message(journey.call(&bearer, 1, "tracker__gone").await).await;
    let told = answer["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(
        told.starts_with("It is not known whether tracker__gone ran"),
        "{told}"
    );
    assert_eq!(answer["result"]["isError"], true);
    assert_eq!(journey.stand_ins.calls().len(), 1);

    let program = journey.call(&bearer, 2, "tracker__wait").await;
    let _portal = journey.stand_ins.next_waiting().await;
    let (answer, _stopped) = tokio::join!(only_message(program), journey.stop());
    assert!(
        answer["result"]["content"][0]["text"]
            .as_str()
            .expect("text")
            .contains("not known")
    );
}

#[tokio::test]
async fn a_dead_portal_leaves_the_other_endpoints_alone() {
    let mut journey = Journey::start(true).await;
    let bearer = journey.bearer(0);
    only_message(journey.call(&bearer, 0, "tracker__add").await).await;
    // The stand-in's place is empty from here on; its port refuses connections.
    journey.stand_ins = StandIns::start().await;

    let mut program = journey.call(&bearer, 1, "tracker__add").await;
    for endpoint in ["session", "coordination", "workspace"] {
        let answer = journey.post(endpoint, Some(&bearer), &list("l")).await;
        assert_eq!(answer.status(), 200, "{endpoint}");
    }
    let listed = journey.post("connectors", Some(&bearer), &list("l")).await;
    assert_eq!(listed.status(), 200);

    let answer = loop {
        tokio::select! {
            biased;
            answer = next_message(&mut program) => break answer.expect("an answer"),
            () = tokio::task::yield_now() => {
                if journey.clock.active_waits().iter().any(|wait| {
                    wait.deadline == journey.clock.monotonic_now().after(Duration::from_secs(5))
                }) {
                    journey.clock.advance(Duration::from_secs(5)).expect("a repeat");
                }
            }
        }
    };
    let told = answer["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(
        told.contains("connector service cannot be reached"),
        "{told}"
    );
    journey.stop().await;
}

#[tokio::test]
async fn only_a_sessions_own_bearer_on_this_mac_reaches_the_connectors() {
    let journey = Journey::start(true).await;
    let bearer = journey.bearer(0);

    assert_eq!(
        journey.post("connectors", None, &list("l")).await.status(),
        401
    );
    let stranger = format!("{bearer}x");
    assert_eq!(
        journey
            .post("connectors", Some(&stranger), &list("l"))
            .await
            .status(),
        401
    );
    let ticket = journey
        .http
        .post(format!("{}/connectors", journey.base))
        .header("accept", "application/json, text/event-stream")
        .header("content-type", "application/json")
        .header("authorization", "SwitchboardTicket a.workspace.ticket")
        .body(list("l").to_string())
        .send()
        .await
        .expect("answer");
    assert_eq!(ticket.status(), 401);
    for (name, value) in [
        ("x-forwarded-for", "100.64.0.1"),
        ("tailscale-user-login", "someone@example.com"),
    ] {
        let forwarded = journey
            .http
            .post(format!("{}/connectors", journey.base))
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .header(name, value)
            .bearer_auth(&bearer)
            .body(list("l").to_string())
            .send()
            .await
            .expect("answer");
        assert_eq!(forwarded.status(), 404, "{name}");
    }
    let socket = reqwest::Client::builder()
        .unix_socket(journey.root.join("c/control.sock"))
        .build()
        .expect("socket client");
    let owner = socket
        .post("http://localhost/mcp/connectors")
        .bearer_auth(&bearer)
        .send()
        .await
        .expect("answer");
    assert_eq!(owner.status(), 404);
    assert!(journey.stand_ins.peer.drain_requests().is_empty());
    journey.stop().await;
}

#[tokio::test]
async fn an_ended_session_calls_nothing_more() {
    let journey = Journey::start(true).await;
    let bearer = journey.bearer(0);
    only_message(journey.call(&bearer, 1, "tracker__add").await).await;
    assert_eq!(journey.stand_ins.calls().len(), 1);

    let mut store =
        ProviderOperationStore::open(&journey.root.join("c/provider-operations.sqlite"))
            .await
            .expect("store");
    let state = store
        .provider_registration_state(&journey.sessions[0])
        .await
        .expect("registration");
    let Some(ProviderRegistrationState::Registered {
        attachment,
        binding,
    }) = state
    else {
        panic!("the session is registered")
    };
    let ending = ProviderSessionEnding::EnrollmentEnded {
        central_session_id: binding.central_session_id,
    };
    let now = journey.clock.utc_now().timestamp_millis();
    assert!(
        store
            .settle_provider_registration(&journey.sessions[0], &attachment, &ending, now)
            .await
            .expect("ending")
    );

    let answer = only_message(journey.call(&bearer, 2, "tracker__add").await).await;
    let told = answer["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(told.contains("has ended this session"), "{told}");
    assert!(journey.stand_ins.calls().is_empty());
    journey.stop().await;
}

#[tokio::test]
async fn without_accounts_there_is_no_connector_endpoint_and_nobody_is_asked() {
    let journey = Journey::start(false).await;
    let bearer = journey.bearer(0);

    let answer = journey.post("connectors", Some(&bearer), &list("l")).await;

    assert_eq!(answer.status(), 404);
    let own = journey.post("session", Some(&bearer), &list("l")).await;
    assert_eq!(own.status(), 200);
    assert!(journey.stand_ins.peer.drain_requests().is_empty());
    journey.stop().await;
}

/// Everything this test process logs, at the finest level.
#[derive(Clone, Default)]
struct CapturedLogs(Arc<Mutex<Vec<u8>>>);

impl CapturedLogs {
    fn install() -> Self {
        let logs = Self::default();
        let writer = logs.clone();
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .init();
        logs
    }

    fn take(&self) -> Vec<u8> {
        let logs = std::mem::take(&mut *self.0.lock().expect("logs"));
        assert!(!logs.is_empty(), "the Host logged something");
        logs
    }
}

impl std::io::Write for CapturedLogs {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| std::io::Error::other("logs"))?
            .extend_from_slice(text);
        Ok(text.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
