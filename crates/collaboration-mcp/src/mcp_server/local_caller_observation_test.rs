//! Real HTTP with a controlled platform observer, session directory and message store.
use crate::api_test_harness::{
    ServedApi, TEST_PROTOCOL_VERSION, TEST_SERVICE_ID, api_config, test_identity,
};
use crate::{LocalCallers, LocalPeerObserver, LookPlace, ObservedAncestor, ObservedConnection};
use collaboration_protocol::{EndpointRef, McpEndpoint, SessionRef};
use collaboration_service::SessionMcpTokenRegistry;
use reqwest::{Client, StatusCode};
use router_clock::ManualClock;
use serde_json::{Value, json};
use std::{
    future::{Future, pending, ready},
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering::SeqCst},
    },
};
use switchboard_harness_baseline::{
    ClaudeRunSessionClaim, ObservedProcessSignature, ObservedRunKey, ObservedSignatureCategory,
    RouterDescent,
};

#[derive(Clone, Copy)]
enum SignatureCase {
    Codex,
    Unknown,
    Failed,
    Held,
}

struct Inspector {
    signature: SignatureCase,
    below_router: bool,
    nested: bool,
    pid: AtomicI32,
    alive: AtomicBool,
    scans: AtomicUsize,
    signatures: AtomicUsize,
    waiting: tokio::sync::Notify,
}

type Reply<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

impl LocalPeerObserver for Inspector {
    fn inspect_connection(
        &self,
        _: SocketAddr,
        _: SocketAddr,
        _: LookPlace,
    ) -> Reply<'_, ObservedConnection> {
        self.scans.fetch_add(1, SeqCst);
        let process = self.pid.load(SeqCst);
        let ancestor = |process, name: &str| ObservedAncestor {
            process,
            name: name.into(),
            file: None,
            is_of_this_user: true,
        };
        let mut ancestry = vec![ancestor(process, "codex")];
        if self.nested {
            ancestry.push(ancestor(8, "agy"))
        }
        Box::pin(ready(ObservedConnection {
            run: Some(ObservedRunKey {
                process,
                started_seconds: 50,
                started_microseconds: 3,
            }),
            descent: if self.below_router {
                RouterDescent::BelowARouter
            } else {
                RouterDescent::NotBelowARouter
            },
            ancestry,
            reaches_the_top: true,
            lookup_error: None,
        }))
    }

    fn process_signature(
        &self,
        _: ObservedRunKey,
    ) -> Reply<'_, Result<ObservedProcessSignature, String>> {
        self.signatures.fetch_add(1, SeqCst);
        let identifier = match self.signature {
            SignatureCase::Failed => return Box::pin(ready(Err("signature failed".into()))),
            SignatureCase::Held => {
                self.waiting.notify_one();
                return Box::pin(pending());
            }
            SignatureCase::Unknown => "unknown",
            SignatureCase::Codex => "codex",
        };
        Box::pin(ready(Ok(ObservedProcessSignature {
            category: ObservedSignatureCategory::DeveloperId,
            status_flags: 0x10001,
            team_id: Some("2DC432GLL2".into()),
            identifier: Some(identifier.into()),
            cdhash_hex: Some("ab".repeat(20)),
            entitlement_keys: vec!["second".into(), "first".into()],
            has_non_empty_der_entitlements: true,
        })))
    }
    fn lookup_claude_session(&self, _: ObservedRunKey) -> Reply<'_, ClaudeRunSessionClaim> {
        panic!("unexpected registry lookup")
    }
    fn is_run_alive(&self, run: ObservedRunKey) -> Reply<'_, bool> {
        assert_eq!(run.process, 41);
        Box::pin(ready(self.alive.load(SeqCst)))
    }
}

struct Rig {
    api: ServedApi,
    inspector: Arc<Inspector>,
    clock: Arc<ManualClock>,
    token: String,
    directory: tempfile::TempDir,
    _log: tracing::subscriber::DefaultGuard,
}

impl Rig {
    fn last_observation(&self) -> String {
        self.log()
            .lines()
            .rfind(|line| line.contains("local_caller_observation:"))
            .expect("tool call must produce an observation")
            .to_owned()
    }

    async fn start(signature: SignatureCase, below_router: bool, nested: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(Arc::new(
                std::fs::File::create(directory.path().join("events")).unwrap(),
            ))
            .finish();
        let log = tracing::subscriber::set_default(subscriber);
        let inspector = Arc::new(Inspector {
            signature,
            below_router,
            nested,
            pid: AtomicI32::new(41),
            alive: AtomicBool::new(true),
            scans: AtomicUsize::new(0),
            signatures: AtomicUsize::new(0),
            waiting: tokio::sync::Notify::new(),
        });
        let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
        let callers = LocalCallers::with_peer_observer(inspector.clone(), clock.clone());
        let messages = super::super::message_tools::fixture_message_operations(clock.clone());
        let mut config = api_config(
            test_identity().build().with_messages(messages),
            directory.path(),
        );
        let tokens = Arc::new(SessionMcpTokenRegistry::new());
        let session = |name: &str| SessionRef {
            endpoint: EndpointRef {
                service_id: TEST_SERVICE_ID.to_owned().try_into().unwrap(),
                endpoint_id: "codex-local".to_owned().try_into().unwrap(),
            },
            session_id: name.to_owned().try_into().unwrap(),
        };
        tokens.admit_interactive_chat(&session("admitted"));
        let minted = tokens.mint_bound(session("launched"), None).unwrap();
        let token = format!("Bearer {}", minted.bearer_token());
        config.mcp_token_authenticator = Some(tokens);
        let api = ServedApi::tcp_with_local_callers(&config, callers, None).await;
        Self {
            api,
            inspector,
            clock,
            token,
            directory,
            _log: log,
        }
    }
    fn log(&self) -> String {
        std::fs::read_to_string(self.directory.path().join("events")).unwrap()
    }
    async fn post(&self, client: &Client, body: Value, bearer: bool) -> (StatusCode, String) {
        let mut request = client
            .post(self.api.url(McpEndpoint::Session))
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", TEST_PROTOCOL_VERSION)
            .json(&body);
        if bearer {
            request = request.header("authorization", &self.token)
        }
        let response = request.send().await.unwrap();
        (response.status(), response.text().await.unwrap())
    }
    async fn call(&self, client: &Client, chat: &str, bearer: bool) -> (StatusCode, String) {
        let request = json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "endpoints_list", "arguments": {},
                "_meta": {"threadId": chat, "ignore": "never-log-this"}}
        });
        self.post(client, request, bearer).await
    }
}

async fn check_message_observation(tool: &str) {
    let rig = Rig::start(SignatureCase::Codex, false, false).await;
    for (caller, chat, kind, verdict) in [
        (Some("sender"), "sender", "returned", "WouldRefuse"),
        (Some("unknown"), "unknown", "refused", "WouldRefuse"),
        (None, "admitted", "refused", "WouldAllow"),
    ] {
        let arguments = caller.map_or_else(|| json!({}), |id| json!({"callerSessionId": id}));
        let request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments, "_meta": {"threadId": chat}}
        });
        let (status, body) = rig.api.post_to(McpEndpoint::Coordination, &request).await;
        assert_eq!(status, StatusCode::OK);
        let answer = &body["result"]["structuredContent"];
        assert_eq!(answer["kind"], kind, "{tool}: {body}");
        match caller {
            Some("sender") if tool == "message_address" => {
                assert_eq!(answer["value"]["address"]["sessionId"], "sender");
            }
            Some("sender") => assert_eq!(answer["value"]["messages"], json!([])),
            Some(_) => assert_eq!(answer["value"]["reason"], "unknownSession"),
            None => assert_eq!(answer["value"]["reason"], "callerRequired"),
        }
        let line = rig.last_observation();
        assert!(
            line.contains(&format!("tool={tool:?}"))
                && line.contains(&format!("observed_chat_id={chat:?}"))
                && line.contains(r#"old_answer_kind="UnprovenDecidedByTool""#)
                && line.contains(&format!("shadow_verdict={verdict:?}"))
                && line.contains("disagreement=true"),
            "{line}"
        );
    }
    rig.api.stop().await;
}

#[tokio::test]
async fn message_address_observation_tracks_the_directory_decision() {
    check_message_observation("message_address").await;
}

#[tokio::test]
async fn message_inbox_observation_tracks_the_directory_decision() {
    check_message_observation("message_inbox").await;
}

#[tokio::test]
async fn logs_both_live_answers_before_an_approval_refusal() {
    let rig = Rig::start(SignatureCase::Codex, false, false).await;
    for (arguments, refused) in [
        (json!({"callerSessionId":"admitted"}), false),
        (json!({}), true),
    ] {
        let (status,body)=rig.api.post_to(McpEndpoint::Coordination,&json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": {"name": "approval_list", "arguments": arguments, "_meta": {"threadId":"admitted"}}
        })).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["result"]["structuredContent"]["kind"] == "authenticationRequired",
            refused,
            "{body}"
        );
    }
    let log = rig.log();
    let calls: Vec<_> = log
        .lines()
        .filter(|line| line.contains("local_caller_observation:"))
        .collect();
    assert_eq!(calls.len(), 2, "{log}");
    assert!(
        calls[0].contains("BelievedAdmittedChat")
            && calls[0].contains("claimed_session_id=")
            && calls[0].contains("disagreement=false"),
        "{log}"
    );
    assert!(
        calls[1].contains("UnprovenWillBeRefused") && calls[1].contains("disagreement=true"),
        "{log}"
    );
    rig.api.stop().await;
}

fn assert_answer((status, body): &(StatusCode, String)) {
    assert_eq!(*status, StatusCode::OK);
    let rpc: Value = serde_json::from_str(body).unwrap();
    assert!(
        rpc.get("result").is_some() && rpc["result"]["isError"] != true,
        "{body}"
    );
}

#[tokio::test]
async fn existing_404_and_bearer_dispatch_never_wait_for_a_signature() {
    for case in [SignatureCase::Held, SignatureCase::Failed] {
        let rig = Rig::start(case, true, false).await;
        let client = Client::new();
        assert_answer(&rig.call(&client, "", true).await);
        assert_eq!(rig.inspector.scans.load(SeqCst), 0);
        let denied = rig.call(&client, "admitted", false).await;
        let expected = "This session has the Router's tools as router-session, router-coordination and router-workspace.";
        assert_eq!(denied, (StatusCode::NOT_FOUND, expected.to_owned()));
        assert_eq!(rig.inspector.signatures.load(SeqCst), 0);
        assert!(!rig.log().contains("local_caller_observation"));
        rig.api.stop().await;
    }
}

#[tokio::test]
async fn one_scan_per_connection_one_signature_per_run_and_each_call_names_its_chat() {
    let rig = Rig::start(SignatureCase::Codex, false, false).await;
    let client = Client::new();
    let initialize = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": TEST_PROTOCOL_VERSION, "capabilities": {},
            "clientInfo": {"name": "test", "version": "1"}}
    });
    let init = rig.post(&client, initialize, false).await;
    assert_answer(&init);
    assert_eq!(rig.inspector.signatures.load(SeqCst), 0);
    let first = rig.call(&client, "admitted", false).await;
    assert_answer(&first);
    assert_eq!(first, rig.call(&client, "new", false).await);
    assert_eq!(rig.inspector.scans.load(SeqCst), 1);
    assert_eq!(first, rig.call(&Client::new(), "admitted", false).await);
    assert_eq!(rig.inspector.scans.load(SeqCst), 2);
    assert_eq!(rig.inspector.signatures.load(SeqCst), 1);
    let log = rig.log();
    assert_eq!(log.matches("local_caller_signature:").count(), 1, "{log}");
    assert!(
        log.contains(r#"entitlement_keys=["first", "second"]"#),
        "{log}"
    );
    assert_eq!(log.matches("signature_cache_hit=true").count(), 2);
    assert!(
        log.contains("WouldAllow")
            && log.contains("ChatNotAdmitted")
            && log.contains("disagreement=true"),
        "{log}"
    );
    assert!(!log.contains("never-log-this"));
    rig.api.stop().await;
}

#[tokio::test]
async fn earlier_codex_calls_show_possible_overlap_only_while_the_run_is_alive() {
    let rig = Rig::start(SignatureCase::Codex, false, false).await;
    let first = rig.call(&Client::new(), "admitted", false).await;
    assert_answer(&first);
    rig.inspector.pid.store(42, SeqCst);
    let other = Client::new();
    assert_eq!(first, rig.call(&other, "admitted", false).await);
    assert!(!rig.log().contains("ConflictingChatRuns"));
    rig.inspector.alive.store(false, SeqCst);
    assert_eq!(first, rig.call(&other, "admitted", false).await);
    let log = rig.log();
    let observations: Vec<_> = log
        .lines()
        .filter(|line| line.contains("local_caller_observation:"))
        .collect();
    assert_eq!(observations.len(), 3);
    assert!(observations[1].contains("other_live_runs_seen_for_chat=[41]"));
    assert!(observations[1].contains("conflicting_live_pids=[]"));
    assert!(observations[1].contains("WouldAllow"));
    assert!(observations[2].contains("other_live_runs_seen_for_chat=[]"));
    assert!(observations[2].contains("WouldAllow"));
    rig.api.stop().await;
}

#[tokio::test]
async fn failures_and_nested_agents_leave_the_tool_answer_unchanged() {
    for (case, nested, reason) in [
        (SignatureCase::Unknown, false, "UnrecognizedProgram"),
        (SignatureCase::Failed, false, "SignatureUnavailable"),
        (SignatureCase::Codex, true, "NestedBelowAgentChat"),
        (SignatureCase::Held, false, "ObservationTimedOut"),
    ] {
        let rig = Rig::start(case, false, nested).await;
        let client = Client::new();
        let baseline = rig.call(&client, "", true).await;
        assert_answer(&baseline);
        let answer = {
            let mut call = std::pin::pin!(rig.call(&client, "admitted", false));
            if matches!(case, SignatureCase::Held) {
                tokio::select! {
                    result=&mut call=>panic!("returned before timeout: {result:?}"),
                    ()=rig.inspector.waiting.notified()=>{}
                }
                rig.clock
                    .advance(std::time::Duration::from_millis(200))
                    .unwrap();
            }
            call.await
        };
        assert_eq!(baseline, answer);
        let log = rig.log();
        assert!(log.contains(reason), "{log}");
        assert_eq!(log.matches("local_caller_observation:").count(), 1);
        rig.api.stop().await;
    }
}

#[tokio::test]
async fn conversation_tools_compare_the_claim_even_when_they_do_not_require_proof() {
    use crate::admitted_chat_http_tests::{chat, session_tools_that_name_their_caller};

    let rig = Rig::start(SignatureCase::Codex, false, false).await;
    let mut actor = chat();
    actor.session_id = "other-chat".to_owned().try_into().unwrap();
    let mut checked = Vec::new();
    for (tool, wants_proof, arguments) in session_tools_that_name_their_caller(&actor) {
        if wants_proof {
            continue;
        }
        let request = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments, "_meta": {"threadId":"admitted"}}
        });
        let (status, body) = rig.api.post_to(McpEndpoint::Session, &request).await;
        assert_eq!(status, StatusCode::OK);
        // The empty fixture has no provider endpoint. The request reached the provider lookup.
        let answer = &body["result"]["structuredContent"];
        assert!(
            matches!(
                answer["kind"].as_str(),
                Some("protocolViolation" | "unavailable")
            ) && answer["message"].as_str().unwrap().contains("endpoint"),
            "{tool}: {body}"
        );
        let line = rig.last_observation();
        for field in [
            format!("tool={tool:?}"),
            "claimed_session_id=\"other-chat\"".into(),
            "UnprovenToolAllowed".into(),
            "WouldRefuse".into(),
            "ClaimedSessionMismatch".into(),
            "disagreement=true".into(),
        ] {
            assert!(line.contains(&field), "missing {field} in {line}");
        }
        checked.push(tool);
    }
    checked.sort_unstable();
    assert_eq!(
        checked,
        [
            "conversation_cancel",
            "conversation_load",
            "conversation_prompt",
            "conversation_resume"
        ]
    );
    rig.api.stop().await;
}

#[test]
fn observed_proof_requirements_match_the_listener_contract() {
    use super::super::named_caller::{UnprovenToolHandling as Handling, unproven_tool_handling};
    use crate::admitted_chat_http_tests::{
        SESSION_TOOLS_WITHOUT_A_CALLER, chat, session_tools_that_name_their_caller,
    };
    for (tool, wants_proof, _) in session_tools_that_name_their_caller(&chat()) {
        assert_eq!(
            unproven_tool_handling(McpEndpoint::Session, tool),
            if wants_proof {
                Handling::Refused
            } else {
                Handling::Allowed
            },
            "{tool}"
        );
    }
    for tool in SESSION_TOOLS_WITHOUT_A_CALLER {
        assert_eq!(
            unproven_tool_handling(McpEndpoint::Session, tool),
            Handling::Allowed,
            "{tool}"
        );
    }
    for endpoint in [McpEndpoint::Coordination, McpEndpoint::Workspace] {
        for tool in crate::endpoint_tool_names(endpoint) {
            let expected = match (endpoint, tool.as_str()) {
                (McpEndpoint::Coordination, "message_address" | "message_inbox") => {
                    Handling::DecidedByTool
                }
                _ => Handling::Refused,
            };
            assert_eq!(unproven_tool_handling(endpoint, &tool), expected, "{tool}");
        }
    }
}

#[tokio::test]
async fn owner_keep_warm_tools_log_the_same_refusal_as_the_listener() {
    let rig = Rig::start(SignatureCase::Codex, false, false).await;
    for tool in [
        "keep_warm_list",
        "keep_warm_set",
        "keep_warm_clear",
        "keep_warm_effective",
    ] {
        let request = json!({
            "jsonrpc":"2.0", "id":1, "method":"tools/call",
            "params":{"name":tool, "arguments":{}, "_meta":{"threadId":"unadmitted"}}
        });
        let (status, body) = rig.api.post_to(McpEndpoint::Coordination, &request).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["result"]["structuredContent"]["value"]["kind"], "ownerSocketRequired",
            "{body}"
        );
        let line = rig.last_observation();
        assert!(
            line.contains(&format!("tool={tool:?}"))
                && line.contains("UnprovenWillBeRefused")
                && line.contains("WouldRefuse")
                && line.contains("disagreement=false"),
            "{line}"
        );
    }
    rig.api.stop().await;
}

#[tokio::test]
async fn unknown_tool_log_stops_at_the_last_complete_character_within_128_bytes() {
    let rig = Rig::start(SignatureCase::Codex, false, false).await;
    for length in [126, 127, 128] {
        let prefix = "a".repeat(length);
        let name = format!("{prefix}éextra");
        let request = json!({
            "jsonrpc":"2.0", "id":1, "method":"tools/call",
            "params":{"name":name, "arguments":{}}
        });
        let (_, body) = rig.api.post_to(McpEndpoint::Session, &request).await;
        assert!(body.get("error").is_some(), "{body}");
        let expected = if length == 126 {
            format!("{prefix}é")
        } else {
            prefix
        };
        let line = rig.last_observation();
        assert!(line.contains(&format!("tool={expected:?}")), "{line}");
    }
    rig.api.stop().await;
}
