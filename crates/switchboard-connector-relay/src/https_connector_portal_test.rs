//! Both HTTPS dialers against stand-in servers on loopback TLS.
use super::*;
use crate::{
    HttpsSessionConnectorTokens, MachineAccess, SessionConnectorTokens as _, SignInRefusal,
    relay_test_fixture::{standing, text},
};
use outbound_tls_peer_test_support::{
    KeyExchangeMatrix, LocalTlsPeer, PeerIdentity, PeerKeyExchange, PeerReply, PeerRequest,
    TlsPeerConfig,
};
use router_clock::{ManualClock, RuntimeClock as _};
use std::{sync::Arc, time::Duration};
use switchboard_message_system::machine_token_port::MachineTokenVersion;
use tokio::sync::mpsc;

fn install_tls() {
    switchboard_outbound_tls::install_post_quantum_tls_provider().unwrap();
}

fn call(name: &str) -> ProgramRequest {
    ProgramRequest::read(&json!({
        "id": "program", "method": "tools/call",
        "params": { "name": name, "arguments": { "n": 1 }, "_meta": { "progressToken": "p" } },
    }))
    .unwrap()
}

async fn peer(
    reply: impl Fn(&PeerRequest) -> PeerReply + Send + Sync + 'static,
) -> (LocalTlsPeer, PeerIdentity) {
    install_tls();
    let identity = PeerIdentity::generate().unwrap();
    let config = TlsPeerConfig::http1(PeerKeyExchange::HybridOrX25519, identity.clone());
    (
        LocalTlsPeer::start(config, Arc::new(reply)).await.unwrap(),
        identity,
    )
}

async fn exchange(url: &str, pem: &str, name: &str) -> (PortalExchange, Vec<Value>) {
    let portal = HttpsConnectorPortal::trusting(pem.as_bytes()).unwrap();
    let (progress, mut told) = mpsc::channel(16);
    let answer = portal
        .exchange(
            PortalRequest {
                url: &url.parse().unwrap(),
                token: &text("canary"),
                request: &call(name),
            },
            progress,
        )
        .await;
    let mut seen = Vec::new();
    while let Some(notification) = told.recv().await {
        seen.push(notification);
    }
    (answer, seen)
}

fn http(status: u16, headers: Vec<(&'static str, String)>, body: &str) -> PeerReply {
    PeerReply::Http {
        status: http::StatusCode::from_u16(status).unwrap(),
        headers,
        body: body.to_owned().into(),
    }
}

const RESPONSE: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[],"later":1}}"#;
const PROGRESS: &str = r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":1,"progress":1}}"#;

#[tokio::test]
async fn both_dialers_complete_against_every_key_exchange_peer() {
    install_tls();
    let session = standing(1, 1, 1);
    let portal_path = format!("/workspaces/{}/mcp", session.workspace_id.as_str());
    let minted = json!({
        "token": "minted", "expiresAt": 300, "portalUrl": format!("https://portal.example{portal_path}"),
    })
    .to_string();
    let matrix = KeyExchangeMatrix::start(
        &[b"h2", b"http/1.1"],
        Arc::new(move |request| {
            if request.path_and_query.starts_with("/api/") {
                PeerReply::json(minted.clone())
            } else {
                PeerReply::json(RESPONSE)
            }
        }),
    )
    .await
    .unwrap();
    let pem = matrix.identity().certificate_pem();

    let portals = matrix
        .prove_each(|_mode, endpoint| {
            let (url, pem) = (endpoint.https_url(&portal_path), pem.clone());
            async move {
                match exchange(&url, &pem, "call_tool").await.0 {
                    PortalExchange::Answered(_) => Ok(()),
                    other => Err(format!("{other:?}")),
                }
            }
        })
        .await
        .unwrap_or_else(|error| panic!("Portal client: {error}"));
    let sign_ins = matrix
        .prove_each(|_mode, endpoint| {
            let (origin, pem) = (endpoint.https_url("/"), pem.clone());
            async move {
                mint(&origin, &pem)
                    .await
                    .map(|_| ())
                    .map_err(|error| format!("{error:?}"))
            }
        })
        .await
        .unwrap_or_else(|error| panic!("sign-in client: {error}"));

    assert_eq!((portals.len(), sign_ins.len()), (4, 4));
}

async fn mint(origin: &str, pem: &str) -> Result<crate::MintedToken, SignInRefusal> {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let access = MachineAccess {
        token: text("machine-canary"),
        version: MachineTokenVersion(1),
        usable_until: clock.monotonic_now(),
        sign_in_origin: origin.parse().unwrap(),
    };
    HttpsSessionConnectorTokens::trusting(clock, pem.as_bytes())
        .unwrap()
        .mint(&standing(1, 1, 1), &access)
        .await
}

#[tokio::test]
async fn a_call_goes_out_as_the_portal_reads_it() {
    let (peer, identity) = peer(|_| PeerReply::json(RESPONSE)).await;
    let (answer, _) = exchange(
        &peer.https_url("/workspaces/w/mcp"),
        &identity.certificate_pem(),
        "añadir",
    )
    .await;

    let Value::Object(expected) = serde_json::from_str(RESPONSE).unwrap() else {
        panic!()
    };
    assert_eq!(answer, PortalExchange::Answered(PortalAnswer(expected)));
    let request = peer.next_request().await.unwrap();
    let header = |name: &str| request.headers[name].to_str().unwrap().to_owned();
    assert_eq!(header("authorization"), "Bearer canary");
    assert_eq!(header("mcp-protocol-version"), "2026-07-28");
    assert_eq!(header("mcp-method"), "tools/call");
    assert_eq!(header("mcp-name"), "=?base64?YcOxYWRpcg==?=");
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["params"]["name"], "añadir");
    assert_eq!(body["params"]["arguments"], json!({ "n": 1 }));
    let meta = &body["params"]["_meta"];
    assert_eq!(
        meta["io.modelcontextprotocol/protocolVersion"],
        "2026-07-28"
    );
    assert_eq!(
        meta["io.modelcontextprotocol/clientCapabilities"],
        json!({})
    );
    assert_eq!(meta["progressToken"], 1);
}

#[tokio::test]
async fn progress_arrives_before_the_answer_of_a_stream() {
    let (peer, identity) = peer(|_| {
        PeerReply::server_sent_events(format!("data: {PROGRESS}\n\ndata: {RESPONSE}\n\n"))
    })
    .await;
    let (answer, progress) = exchange(
        &peer.https_url("/workspaces/w/mcp"),
        &identity.certificate_pem(),
        "x",
    )
    .await;
    assert!(matches!(answer, PortalExchange::Answered(_)));
    assert_eq!(progress, [serde_json::from_str::<Value>(PROGRESS).unwrap()]);
}

#[tokio::test]
async fn each_ending_says_only_what_is_known() {
    let refused = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32014,"message":"no"}}"#;
    let json_type = || vec![("content-type", "application/json".to_owned())];
    for (reply, expected) in [
        (
            http(200, json_type(), refused),
            PortalExchange::CallerRefused,
        ),
        (http(401, json_type(), "{}"), PortalExchange::CallerRefused),
        (
            http(404, json_type(), "{}"),
            PortalExchange::RequestRefused { status: 404 },
        ),
        (
            http(429, vec![("retry-after", "9".to_owned())], ""),
            PortalExchange::Busy {
                retry_after: Some(Duration::from_secs(9)),
            },
        ),
        (http(503, vec![], "busy"), PortalExchange::AnswerLost),
        (
            http(200, json_type(), r#"{"cut":"#),
            PortalExchange::AnswerLost,
        ),
        (
            PeerReply::server_sent_events(format!("data: {PROGRESS}\n\n")),
            PortalExchange::AnswerLost,
        ),
    ] {
        let (peer, identity) = peer(move |_| reply.clone()).await;
        let (answer, _) = exchange(
            &peer.https_url("/workspaces/w/mcp"),
            &identity.certificate_pem(),
            "x",
        )
        .await;
        assert_eq!(answer, expected);
        assert_eq!(peer.drain_requests().len(), 1, "{expected:?}");
    }
}

#[tokio::test]
async fn nothing_is_sent_where_nobody_listens_or_the_certificate_is_unknown() {
    let (peer, identity) = peer(|_| PeerReply::json(RESPONSE)).await;
    let url = peer.https_url("/workspaces/w/mcp");
    let stranger = PeerIdentity::generate().unwrap().certificate_pem();
    assert_eq!(
        exchange(&url, &stranger, "x").await.0,
        PortalExchange::NotSent
    );
    assert!(peer.drain_requests().is_empty());

    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let url = format!("https://127.0.0.1:{port}/workspaces/w/mcp");
    assert_eq!(
        exchange(&url, &identity.certificate_pem(), "x").await.0,
        PortalExchange::NotSent
    );
}

#[tokio::test]
async fn a_redirect_takes_neither_token_along() {
    let (elsewhere, _) = peer(|_| PeerReply::json(RESPONSE)).await;
    let target = elsewhere.https_url("/workspaces/w/mcp");
    let (peer, identity) = peer(move |_| http(307, vec![("location", target.clone())], "")).await;
    let pem = identity.certificate_pem();

    assert_eq!(
        exchange(&peer.https_url("/workspaces/w/mcp"), &pem, "x")
            .await
            .0,
        PortalExchange::RequestRefused { status: 307 }
    );
    assert_eq!(
        mint(&peer.https_url("/"), &pem).await.unwrap_err(),
        SignInRefusal::RequestRefused { status: 307 }
    );
    assert!(elsewhere.drain_observations().is_empty());
    assert_eq!(peer.drain_requests().len(), 2);
}

#[tokio::test]
async fn sign_in_is_asked_as_agreed_and_each_answer_is_read() {
    let session = standing(1, 1, 1);
    let (peer_server, identity) = peer(|_| {
        http(
            200,
            // Sign-in's own clock says how long the token lives.
            vec![("date", "Fri, 25 Dec 2026 12:00:00 GMT".to_owned())],
            r#"{"token":"t","expiresAt":1798200240,"portalUrl":"https://p.example/x","later":1}"#,
        )
    })
    .await;
    let minted = mint(&peer_server.https_url("/"), &identity.certificate_pem())
        .await
        .unwrap();
    assert_eq!(minted.lifetime, Duration::from_secs(240));
    let request = peer_server.next_request().await.unwrap();
    assert_eq!(
        request.path_and_query,
        format!(
            "/api/fleet/organizations/{}/workspaces/{}/mcp-session-token",
            session.enrollment.organization_id.as_str(),
            session.workspace_id.as_str()
        )
    );
    assert_eq!(request.headers["authorization"], "Bearer machine-canary");
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).unwrap(),
        json!({
            "centralSessionId": session.central_session_id.as_str(),
            "routerRunId": session.router_run_id.as_str(),
        })
    );
    for unwanted in ["cookie", "dpop", "origin", "sec-fetch-site", "upgrade"] {
        assert!(!request.headers.contains_key(unwanted), "{unwanted}");
    }

    let later = |seconds| SignInRefusal::TryLater {
        retry_after: Some(Duration::from_secs(seconds)),
    };
    for (status, reason, expected) in [
        (
            401,
            "machine-token-invalid",
            SignInRefusal::MachineTokenInvalid,
        ),
        (
            401,
            "credential-ambiguous",
            SignInRefusal::RequestRefused { status: 401 },
        ),
        (403, "enrollment-refused", SignInRefusal::EnrollmentRefused),
        (
            403,
            "organization-refused",
            SignInRefusal::OrganizationRefused,
        ),
        (
            403,
            "browser-context-refused",
            SignInRefusal::RequestRefused { status: 403 },
        ),
        (
            400,
            "invalid-request",
            SignInRefusal::RequestRefused { status: 400 },
        ),
        (
            404,
            "not-found",
            SignInRefusal::RequestRefused { status: 404 },
        ),
        (429, "rate-limited", later(5)),
        (503, "authorization-unavailable", later(5)),
        (200, "not a token", SignInRefusal::UnreadableAnswer),
    ] {
        let (peer, identity) = peer(move |_| {
            http(
                status,
                vec![("retry-after", "5".to_owned())],
                &json!({ "error": reason }).to_string(),
            )
        })
        .await;
        let answer = mint(&peer.https_url("/"), &identity.certificate_pem()).await;
        assert_eq!(answer.unwrap_err(), expected, "{status} {reason}");
    }
}
