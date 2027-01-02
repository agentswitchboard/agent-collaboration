//! A scripted Sign-in token endpoint on a real loopback socket, for the Mac's
//! real `SignInClient` (its reqwest transport, its 30-second wait and its
//! answer decoder). The endpoint keeps one refresh-token family: presenting the
//! current token rotates it, presenting the token it replaced inside the
//! configured replay window answers the same grant again, and anything else
//! revokes the family.
//!
//! The replay window is a parameter of this simulation. Sign-in's actual
//! server-side replay window is validated on the `switchboard-public` side
//! (`verification-standard.md`); these cases pin only what the Mac needs from
//! it.

use std::{
    collections::VecDeque,
    fmt::Write as _,
    sync::{Arc, Weak},
    time::Duration,
};

use collaboration_central_conformance::signin_fixtures as signed;
use collaboration_central_tokio::test_support::MachineLinkFixture;
use router_clock::{ClockInstant, ClockNow, ManualClock};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Mutex, mpsc},
    task::JoinHandle,
};

pub(super) const INITIAL_REFRESH: &str = "sim-refresh-0";
const TOKEN_PATH: &str = "/api/auth/oauth2/token";
const GRANT_LIFETIME_SECONDS: u64 = 600;

/// What the endpoint does with the next request it reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SignInStep {
    /// Apply the family rule and answer.
    Answer,
    /// Answer 503 `temporarily_unavailable`, with no effect on the family.
    Unavailable { retry_after: Option<u64> },
    /// Answer a transient status (429 or a 5xx) with a gateway page instead
    /// of a JSON refusal, with no effect on the family.
    Transient {
        status: u16,
        retry_after: Option<u64>,
        page: GatewayPage,
    },
    /// Answer a non-transient reply, with no effect on the family.
    Terminal(TerminalAnswer),
    /// Cut the connection after reading the request, with no effect: to the
    /// Mac this is the network failing mid-request.
    CutBeforeEffect,
    /// Apply the family rule, then cut the connection: the answer is lost.
    CommitThenCut,
    /// Apply the family rule, then hold the answer until the Mac gives up.
    CommitThenStall,
}

/// The body a gateway or overloaded Sign-in puts behind a transient status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GatewayPage {
    Empty,
    Html,
    /// 70 KiB of HTML, above the Mac's 64 KiB answer cap.
    OversizedHtml,
}

/// A non-transient reply the Mac must not treat as a reason to retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TerminalAnswer {
    InvalidClient,
    MalformedGrant,
    /// A 200 whose body exceeds the Mac's 64 KiB answer cap.
    OversizedGrant,
    /// A 403 whose body claims a transient refusal: the status decides.
    Forbidden,
}

const OVERSIZED_BYTES: usize = 70 * 1024;

impl GatewayPage {
    fn body(self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Html => "<html><body><h1>Upstream unavailable</h1></body></html>".to_owned(),
            Self::OversizedHtml => "<p>upstream unavailable</p>"
                .chars()
                .cycle()
                .take(OVERSIZED_BYTES)
                .collect(),
        }
    }
}

impl TerminalAnswer {
    fn reply(self) -> (u16, String) {
        match self {
            Self::InvalidClient => (400, r#"{"error":"invalid_client"}"#.to_owned()),
            Self::MalformedGrant => (200, "<html>not a token grant</html>".to_owned()),
            Self::OversizedGrant => (200, " ".repeat(OVERSIZED_BYTES)),
            Self::Forbidden => (403, r#"{"error":"temporarily_unavailable"}"#.to_owned()),
        }
    }
}

/// What one request did to the refresh-token family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FamilyEffect {
    None,
    Rotated,
    Replayed,
    Refused,
}

/// What reached the Mac for one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Delivery {
    Answered,
    Unavailable,
    Cut,
    Stalled,
}

#[derive(Clone, Debug)]
pub(super) struct SignInExchange {
    pub(super) at: ClockInstant,
    pub(super) presented: String,
    pub(super) effect: FamilyEffect,
    pub(super) delivery: Delivery,
}

pub(super) struct SignInConfig {
    pub(super) replay_window: Duration,
    pub(super) revoked: bool,
    pub(super) steps: Vec<SignInStep>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FamilySnapshot {
    pub(super) current: String,
    pub(super) rotations: u32,
    pub(super) revoked: bool,
}

struct PriorToken {
    token: String,
    rotated_at: ClockInstant,
    grant: String,
}

struct RefreshFamily {
    current: String,
    prior: Option<PriorToken>,
    revoked: bool,
    rotations: u32,
    replay_window: Duration,
}

struct EndpointState {
    steps: VecDeque<SignInStep>,
    family: RefreshFamily,
}

struct Endpoint {
    state: Mutex<EndpointState>,
    clock: Arc<ManualClock>,
    // Central's host closes its fixture only once every strong handle is gone.
    central: Weak<MachineLinkFixture>,
    machine: String,
    enrollment: String,
    exchanges: mpsc::UnboundedSender<SignInExchange>,
}

impl Endpoint {
    /// Asks Central for this enrollment's grant and signs the access token
    /// Sign-in would issue with it.
    async fn mint_access(&self) -> String {
        let central = self.central.upgrade().unwrap();
        let organization = central.organization_id.as_str().to_owned();
        let runtime = central
            .host
            .central(&central.organization_id)
            .await
            .unwrap();
        let grant = runtime
            .decide_machine_token(
                &serde_json::from_value(serde_json::json!({
                    "organizationId": organization,
                    "enrollmentId": self.enrollment,
                    "clientId": self.enrollment,
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        let grant = serde_json::to_value(grant).unwrap();
        assert_eq!(grant.get("result"), Some(&serde_json::json!("grant")));
        let grant_expires_at = grant
            .get("grantExpiresAt")
            .and_then(serde_json::Value::as_i64)
            .unwrap();
        signed::machine_token(
            &organization,
            &self.machine,
            &self.enrollment,
            self.clock.utc_now().timestamp(),
            grant_expires_at,
        )
        .unwrap()
    }
}

/// The Mac's machine and the enrollment Central approved for it.
pub(super) struct MacEnrollment {
    pub(super) machine: String,
    pub(super) enrollment: String,
}

pub(super) struct ScriptedSignIn {
    pub(super) issuer: reqwest::Url,
    endpoint: Arc<Endpoint>,
    exchanges: mpsc::UnboundedReceiver<SignInExchange>,
    server: JoinHandle<()>,
}

impl ScriptedSignIn {
    pub(super) async fn start(
        clock: Arc<ManualClock>,
        central: &Arc<MachineLinkFixture>,
        mac: MacEnrollment,
        config: SignInConfig,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        let (exchanges_out, exchanges) = mpsc::unbounded_channel();
        let endpoint = Arc::new(Endpoint {
            state: Mutex::new(EndpointState {
                steps: config.steps.into(),
                family: RefreshFamily {
                    current: INITIAL_REFRESH.to_owned(),
                    prior: None,
                    revoked: config.revoked,
                    rotations: 0,
                    replay_window: config.replay_window,
                },
            }),
            clock,
            central: Arc::downgrade(central),
            machine: mac.machine,
            enrollment: mac.enrollment,
            exchanges: exchanges_out,
        });
        let serving = endpoint.clone();
        let server = tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                tokio::spawn(serve_exchange(serving.clone(), socket));
            }
        });
        Self {
            issuer,
            endpoint,
            exchanges,
            server,
        }
    }

    pub(super) async fn next_exchange(&mut self) -> SignInExchange {
        self.exchanges.recv().await.unwrap()
    }

    pub(super) fn assert_quiet(&mut self) {
        let extra = self.exchanges.try_recv();
        assert!(extra.is_err(), "unexpected sign-in request: {extra:?}");
    }

    pub(super) async fn family(&self) -> FamilySnapshot {
        let state = self.endpoint.state.lock().await;
        FamilySnapshot {
            current: state.family.current.clone(),
            rotations: state.family.rotations,
            revoked: state.family.revoked,
        }
    }

    pub(super) async fn assert_script_spent(&self) {
        assert!(self.endpoint.state.lock().await.steps.is_empty());
    }
}

impl Drop for ScriptedSignIn {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn serve_exchange(endpoint: Arc<Endpoint>, mut socket: TcpStream) {
    let presented = read_refresh_request(&mut socket, &endpoint.enrollment).await;
    let at = endpoint.clock.monotonic_now();
    let mut state = endpoint.state.lock().await;
    let step = state.steps.pop_front().unwrap_or(SignInStep::Answer);
    let record = |effect, delivery| {
        endpoint
            .exchanges
            .send(SignInExchange {
                at,
                presented: presented.clone(),
                effect,
                delivery,
            })
            .unwrap();
    };
    match step {
        SignInStep::Unavailable { retry_after } => {
            drop(state);
            let body = r#"{"error":"temporarily_unavailable"}"#;
            write_answer(&mut socket, 503, retry_after, body).await;
            record(FamilyEffect::None, Delivery::Unavailable);
        }
        // These record before answering, so a case sees the exchange before
        // the Mac can arm anything in reaction to it.
        SignInStep::Transient {
            status,
            retry_after,
            page,
        } => {
            drop(state);
            record(FamilyEffect::None, Delivery::Unavailable);
            write_answer(&mut socket, status, retry_after, &page.body()).await;
        }
        SignInStep::Terminal(answer) => {
            drop(state);
            record(FamilyEffect::None, Delivery::Answered);
            let (status, body) = answer.reply();
            write_answer(&mut socket, status, None, &body).await;
        }
        SignInStep::CutBeforeEffect => {
            drop(state);
            drop(socket);
            record(FamilyEffect::None, Delivery::Cut);
        }
        SignInStep::Answer | SignInStep::CommitThenCut | SignInStep::CommitThenStall => {
            let (effect, status, body) =
                apply_family_rule(&endpoint, &mut state, &presented, at).await;
            drop(state);
            match step {
                SignInStep::Answer => {
                    write_answer(&mut socket, status, None, &body).await;
                    record(effect, Delivery::Answered);
                }
                SignInStep::CommitThenCut => {
                    drop(socket);
                    record(effect, Delivery::Cut);
                }
                _ => {
                    record(effect, Delivery::Stalled);
                    // Hold the answer until the Mac closes its side.
                    let mut rest = [0_u8; 64];
                    while matches!(socket.read(&mut rest).await, Ok(read) if read > 0) {}
                }
            }
        }
    }
}

async fn apply_family_rule(
    endpoint: &Endpoint,
    state: &mut EndpointState,
    presented: &str,
    at: ClockInstant,
) -> (FamilyEffect, u16, String) {
    let refused = || {
        (
            FamilyEffect::Refused,
            400,
            r#"{"error":"invalid_grant"}"#.to_owned(),
        )
    };
    let family = &mut state.family;
    if family.revoked {
        return refused();
    }
    if presented == family.current {
        let access = endpoint.mint_access().await;
        let next = format!("sim-refresh-{}", family.rotations + 1);
        let expires_at =
            endpoint.clock.utc_now().timestamp() + i64::try_from(GRANT_LIFETIME_SECONDS).unwrap();
        let grant = serde_json::json!({
            "access_token": access,
            "refresh_token": next,
            "expires_in": GRANT_LIFETIME_SECONDS,
            "expires_at": expires_at,
            "token_type": "Bearer",
            "scope": "offline_access",
            "machine_client_id": endpoint.enrollment,
        })
        .to_string();
        family.prior = Some(PriorToken {
            token: std::mem::replace(&mut family.current, next),
            rotated_at: at,
            grant: grant.clone(),
        });
        family.rotations += 1;
        return (FamilyEffect::Rotated, 200, grant);
    }
    if let Some(prior) = &family.prior
        && prior.token == presented
        && at.saturating_duration_since(prior.rotated_at) <= family.replay_window
    {
        return (FamilyEffect::Replayed, 200, prior.grant.clone());
    }
    // A token outside the family, or a replaced token past the window, is reuse.
    family.revoked = true;
    refused()
}

async fn read_refresh_request(socket: &mut TcpStream, enrollment: &str) -> String {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 1024];
    let header_end = loop {
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }
        let read = socket.read(&mut chunk).await.unwrap();
        assert_ne!(read, 0, "the client closed before sending its request");
        bytes.extend_from_slice(chunk.get(..read).unwrap());
    };
    let head = std::str::from_utf8(bytes.get(..header_end).unwrap()).unwrap();
    assert!(
        head.starts_with(&format!("POST {TOKEN_PATH} HTTP/1.1\r\n")),
        "{head}"
    );
    let length: usize = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().unwrap())
        })
        .unwrap();
    while bytes.len() < header_end + length {
        let read = socket.read(&mut chunk).await.unwrap();
        assert_ne!(read, 0, "the client closed before sending its form");
        bytes.extend_from_slice(chunk.get(..read).unwrap());
    }
    let form = std::str::from_utf8(bytes.get(header_end..).unwrap()).unwrap();
    // The family's tokens and identifiers need no percent-encoding.
    assert!(!form.contains('%'), "{form}");
    let field = |key: &str| {
        form.split('&')
            .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
            .unwrap()
            .to_owned()
    };
    assert_eq!(field("grant_type"), "refresh_token");
    assert_eq!(field("client_id"), enrollment);
    field("refresh_token")
}

async fn write_answer(socket: &mut TcpStream, status: u16, retry_after: Option<u64>, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        504 => "Gateway Timeout",
        _ => "Service Unavailable",
    };
    let mut answer = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncache-control: no-store\r\ncontent-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    if let Some(seconds) = retry_after {
        write!(answer, "retry-after: {seconds}\r\n").unwrap();
    }
    answer.push_str("\r\n");
    answer.push_str(body);
    // The Mac may already have given up on this request.
    let _ = socket.write_all(answer.as_bytes()).await;
    let _ = socket.shutdown().await;
}
