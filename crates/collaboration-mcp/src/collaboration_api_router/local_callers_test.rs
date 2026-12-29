//! The listener over real HTTP. Only the look at the calling program is a stand-in.

use super::{CallerDescent, LONGEST_LOOK, LocalCallers, LookPlace, MOST_LOOKS, SERVED_IN_DOUBT};
use crate::ProxyAuthority;
use crate::api_test_harness::{
    ServedApi, TEST_PROTOCOL_VERSION, TEST_SERVICE_ID, api_config, test_identity,
};
use collaboration_protocol::{EndpointId, EndpointRef, McpEndpoint, SessionId, SessionRef};
use collaboration_service::SessionMcpTokenRegistry;
use reqwest::StatusCode;
use router_clock::{ClockInstant, ManualClock};
use serde_json::{Value, json};
use std::{
    future::Future,
    net::SocketAddr,
    num::NonZeroU16,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use switchboard_harness_baseline::RouterDescent;

/// Answers each look with `answer`. Without one the look hangs and keeps its place, also after
/// nobody waits for it any more. Keeps the connections it was asked about.
struct StandIn {
    answer: Option<RouterDescent>,
    asked: Mutex<Vec<(SocketAddr, SocketAddr)>>,
    hanging: Mutex<Vec<LookPlace>>,
}

impl CallerDescent for StandIn {
    fn of_connection(
        &self,
        caller: SocketAddr,
        listener: SocketAddr,
        place: LookPlace,
    ) -> Pin<Box<dyn Future<Output = RouterDescent> + Send + '_>> {
        self.asked.lock().unwrap().push((caller, listener));
        match self.answer.clone() {
            Some(answer) => Box::pin(std::future::ready(answer)),
            None => {
                self.hanging.lock().unwrap().push(place);
                Box::pin(std::future::pending())
            }
        }
    }
}

struct Rig {
    api: ServedApi,
    programs: Arc<StandIn>,
    clock: Arc<ManualClock>,
    session_token: String,
    _directory: tempfile::TempDir,
}

impl Rig {
    async fn start(answer: Option<RouterDescent>, proxy: Option<ProxyAuthority>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let tokens = Arc::new(SessionMcpTokenRegistry::new());
        let session = SessionRef {
            endpoint: EndpointRef {
                service_id: TEST_SERVICE_ID.to_owned().try_into().unwrap(),
                endpoint_id: EndpointId::try_from("antigravity-local".to_owned()).unwrap(),
            },
            session_id: SessionId::try_from("a-session".to_owned()).unwrap(),
        };
        let bearer = tokens.mint_bound(session, None).unwrap();
        let session_token = format!("Bearer {}", bearer.bearer_token());
        let mut config = api_config(test_identity().build(), directory.path());
        config.mcp_token_authenticator = Some(tokens);
        let programs = Arc::new(StandIn {
            answer,
            asked: Mutex::default(),
            hanging: Mutex::default(),
        });
        let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
        let callers = LocalCallers::new(programs.clone(), clock.clone());
        Self {
            api: ServedApi::tcp_with_local_callers(&config, callers, proxy).await,
            programs,
            clock,
            session_token,
            _directory: directory,
        }
    }

    /// Asks `endpoint` for its tools.
    async fn ask(
        &self,
        program: &reqwest::Client,
        endpoint: McpEndpoint,
        credential: Option<&str>,
    ) -> (StatusCode, String) {
        let mut request = program
            .post(self.api.url(endpoint))
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", TEST_PROTOCOL_VERSION)
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}));
        if let Some(credential) = credential {
            request = request.header("authorization", credential);
        } else if let Some(proof) = self.api.readiness_proof() {
            request = request.header(crate::READINESS_PROOF_HEADER, proof.header_value());
        }
        let response = request.send().await.unwrap();
        (response.status(), response.text().await.unwrap())
    }

    fn looks(&self) -> usize {
        self.programs.asked.lock().unwrap().len()
    }

    /// Until this many requests wait for their answer or a place.
    async fn until_waiting(&self, requests: usize) {
        while self.clock.active_waits().len() < requests {
            tokio::task::yield_now().await;
        }
    }
}

fn unknown() -> RouterDescent {
    RouterDescent::Unknown {
        why: "a stand-in".to_owned(),
    }
}

fn offers_tools((status, body): &(StatusCode, String)) -> bool {
    let answer: Value = serde_json::from_str(body).unwrap_or_default();
    let tools = answer["result"]["tools"].as_array();
    *status == StatusCode::OK && tools.is_some_and(|tools| !tools.is_empty())
}

#[tokio::test]
async fn only_a_session_of_a_router_is_offered_nothing() {
    for (answer, is_offered) in [
        (RouterDescent::BelowARouter, false),
        (RouterDescent::NotBelowARouter, true),
        (unknown(), true),
    ] {
        let rig = Rig::start(Some(answer.clone()), None).await;
        for endpoint in McpEndpoint::ALL {
            let offered = rig.ask(&reqwest::Client::new(), endpoint, None).await;
            assert_eq!(offers_tools(&offered), is_offered, "{answer:?} {offered:?}");
            if !is_offered {
                let words = "This session has the Router's tools as router-session, \
                             router-coordination and router-workspace.";
                assert_eq!(offered, (StatusCode::NOT_FOUND, words.to_owned()));
            }
        }
        rig.api.stop().await;
    }
}

#[tokio::test]
async fn a_request_with_a_token_is_judged_by_the_token_alone() {
    let rig = Rig::start(Some(RouterDescent::BelowARouter), None).await;
    let program = reqwest::Client::new();
    let ask = |token| rig.ask(&program, McpEndpoint::Coordination, Some(token));

    let with_its_token = ask(&rig.session_token).await;
    let with_an_unknown_one = ask("Bearer unknown").await;

    assert!(offers_tools(&with_its_token), "{with_its_token:?}");
    assert_eq!(with_an_unknown_one.0, StatusCode::UNAUTHORIZED);
    assert_eq!(rig.looks(), 0);
    rig.api.stop().await;
}

#[tokio::test]
async fn a_connection_is_looked_up_once_and_each_connection_for_itself() {
    let rig = Rig::start(Some(RouterDescent::BelowARouter), None).await;
    // One client keeps its connection open between its requests.
    let first = reqwest::Client::new();
    for endpoint in [McpEndpoint::Session, McpEndpoint::Workspace] {
        assert_eq!(
            rig.ask(&first, endpoint, None).await.0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(rig.looks(), 1);

    rig.ask(&reqwest::Client::new(), McpEndpoint::Session, None)
        .await;

    let asked = rig.programs.asked.lock().unwrap().clone();
    let [(first_caller, listener), (second_caller, same_listener)] = asked[..] else {
        panic!("{asked:?}");
    };
    assert_ne!(first_caller, second_caller);
    assert_eq!(listener, same_listener);
    let url = rig.api.url(McpEndpoint::Session);
    assert!(url.contains(&listener.to_string()), "{url} {listener}");
    rig.api.stop().await;
}

#[tokio::test]
async fn a_request_waits_for_a_late_answer_only_as_long_as_agreed() {
    // Arrange
    let rig = Rig::start(None, None).await;
    let program = reqwest::Client::new();
    let deadline = ClockInstant::ZERO.after(LONGEST_LOOK);
    let just_before = LONGEST_LOOK - Duration::from_millis(1);

    // Act: it still waits just before the end of its time, and is served then.
    let served = {
        let mut asking = std::pin::pin!(rig.ask(&program, McpEndpoint::Session, None));
        for step in [Duration::ZERO, just_before] {
            rig.clock.advance(step).unwrap();
            tokio::select! {
                answered = &mut asking => panic!("answered early: {answered:?}"),
                () = rig.clock.not_due_check_now(deadline) => {}
            }
        }
        rig.clock.advance(Duration::from_millis(1)).unwrap();
        asking.await
    };

    // Assert
    assert!(offers_tools(&served), "{served:?}");

    // The answer counts for the connection: the next request does not wait again.
    let next = rig.ask(&program, McpEndpoint::Workspace, None).await;
    assert!(offers_tools(&next), "{next:?}");
    assert_eq!(rig.looks(), 1);
    rig.api.stop().await;
}

#[tokio::test]
async fn the_listener_for_other_devices_does_not_look() {
    let proxy = ProxyAuthority::new("node.example.ts.net".to_owned(), NonZeroU16::MIN).unwrap();
    let rig = Rig::start(Some(RouterDescent::BelowARouter), Some(proxy)).await;

    let offered = rig
        .ask(&reqwest::Client::new(), McpEndpoint::Session, None)
        .await;

    assert!(offers_tools(&offered), "{offered:?}");
    assert_eq!(rig.looks(), 0);
    rig.api.stop().await;
}

#[tokio::test]
async fn the_log_names_a_program_in_doubt_once_however_often_it_connects() {
    // Arrange: the listener runs on this thread, so its lines come here.
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("log");
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(Arc::new(std::fs::File::create(&log).unwrap()))
        .finish();
    let _here = tracing::subscriber::set_default(subscriber);
    let rig = Rig::start(Some(unknown()), None).await;

    // Act
    for _ in 0..3 {
        rig.ask(&reqwest::Client::new(), McpEndpoint::Session, None)
            .await;
    }

    // Assert
    let log = std::fs::read_to_string(log).unwrap();
    let levels: Vec<_> = log
        .lines()
        .filter(|line| line.contains(SERVED_IN_DOUBT))
        .filter_map(|line| line.split_whitespace().nth(1))
        .collect();
    assert_eq!(levels, ["INFO", "DEBUG", "DEBUG"], "{log}");
    assert_eq!(rig.looks(), 3);
    rig.api.stop().await;
}

/// Each request comes on a connection of its own.
async fn ask_on_new_connections(rig: &Rig, count: usize) -> Vec<(StatusCode, String)> {
    let requests = (0..count).map(|_| async {
        let program = reqwest::Client::new();
        rig.ask(&program, McpEndpoint::Session, None).await
    });
    futures_util::future::join_all(requests).await
}

#[tokio::test]
async fn looks_that_hang_keep_their_places_and_hold_up_nobody_else() {
    let rig = Rig::start(None, None).await;
    let rig = &rig;
    // Waits until `count` requests wait, and lets their time pass.
    let served_in_time = async |count| {
        let mut asking = std::pin::pin!(ask_on_new_connections(rig, count));
        tokio::select! {
            answered = &mut asking => panic!("answered early: {answered:?}"),
            () = rig.until_waiting(count) => {}
        }
        rig.clock.advance(LONGEST_LOOK).unwrap();
        asking.await
    };

    // More connections than places: all are served in the time of one look.
    let served = served_in_time(MOST_LOOKS + 2).await;
    assert!(served.iter().all(offers_tools), "{served:?}");
    assert_eq!(rig.looks(), MOST_LOOKS);

    // Nobody waits for those looks any more, but they still run.
    let served = served_in_time(1).await;
    assert!(served.iter().all(offers_tools), "{served:?}");
    assert_eq!(rig.looks(), MOST_LOOKS);

    // They end, and their places are free again.
    rig.programs.hanging.lock().unwrap().clear();
    let served = served_in_time(1).await;
    assert!(served.iter().all(offers_tools), "{served:?}");
    assert_eq!(rig.looks(), MOST_LOOKS + 1);
}

#[tokio::test]
async fn a_program_that_opens_more_connections_than_places_is_known_on_each() {
    let rig = Rig::start(Some(RouterDescent::BelowARouter), None).await;

    let answers = ask_on_new_connections(&rig, 3 * MOST_LOOKS).await;

    let refused = |(status, _): &(StatusCode, String)| *status == StatusCode::NOT_FOUND;
    assert!(answers.iter().all(refused), "{answers:?}");
    assert_eq!(rig.looks(), 3 * MOST_LOOKS);
    rig.api.stop().await;
}

#[tokio::test]
async fn a_stop_of_the_router_does_not_wait_for_a_look() {
    let rig = Rig::start(None, None).await;
    let request = reqwest::Client::new()
        .post(rig.api.url(McpEndpoint::Session))
        .header("accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}));
    let asking = tokio::spawn(request.send());
    rig.until_waiting(1).await;

    // The clock stands still, so the time of the look never ends.
    rig.api.stop().await;

    assert_eq!(rig.programs.asked.lock().unwrap().len(), 1);
    // It was answered or its connection was closed; it does not hang.
    let _ended = asking.await.unwrap();
}
