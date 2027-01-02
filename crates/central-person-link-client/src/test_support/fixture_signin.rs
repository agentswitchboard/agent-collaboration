use std::{
    collections::{HashSet, VecDeque},
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    Form, Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    serve::Listener,
};
use central_link_protocol::{
    CentralCall, CorrelationId,
    person_link_rpc::{
        CreateOrganizationWorkspace, ListOrganizationWorkspaces, SetMachineWorkspaceAllowance,
    },
};
use router_clock::RuntimeClock;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, pki_types::PrivateKeyDer},
    server::TlsStream,
};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

pub use super::approval_relay_fault::ApprovalRelayFault;
use super::approval_relay_fault::{
    approval_reply_with_fault, closes_after_allowance_reply, scripted_approval_reply,
};
use super::fixture_authority::{
    ADMIN_AUDIENCE, CLIENT_ID, FixtureCredential, FixturePerson, IssuerKey, LoginKey,
    authority_claims, fleet_claims, fresh_request_id, verify_dpop,
};
use super::scripted_refusal::ScriptedRefusal;
use crate::FleetCredentialStore;

/// Audience of the bearer this fixture mints for central's `/ws/cli` route.
pub const CLI_LINK_AUDIENCE: &str = "https://central.example.invalid/ws-cli";
/// Audience central configures for `/ws/web`; this fixture never mints one itself.
pub const WEB_LINK_AUDIENCE: &str = "https://central.example.invalid/ws-web";
/// The web app origin the approval journeys' central admits on `/ws/web`: the
/// shared conformance fixture's issuer origin.
pub const ALLOWED_WEB_ORIGIN: &str = "https://sign-in.example.invalid";

#[path = "fixture_central_socket.rs"]
mod fixture_central_socket;
use fixture_central_socket::upgrade_cli_socket;

const TOKEN_PATH: &str = "/api/auth/oauth2/token";
const CLI_TOKEN_ROUTE: &str = "/api/fleet/organizations/{organization}/ws/cli-token";
const CLI_SOCKET_ROUTE: &str = "/v1/organizations/{organization}/ws/cli";

pub struct TestTlsListener {
    pub tcp: TcpListener,
    acceptor: TlsAcceptor,
}

impl TestTlsListener {
    pub fn new(tcp: TcpListener) -> (Self, reqwest::Certificate) {
        let identity = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
        let certificate = identity.cert.der().clone();
        let trusted = reqwest::Certificate::from_der(certificate.as_ref()).unwrap();
        let config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate],
                PrivateKeyDer::Pkcs8(identity.signing_key.serialize_der().into()),
            )
            .unwrap();
        (
            Self {
                tcp,
                acceptor: TlsAcceptor::from(Arc::new(config)),
            },
            trusted,
        )
    }

    pub async fn loopback_peer(&self) -> Self {
        Self {
            tcp: TcpListener::bind("127.0.0.1:0").await.unwrap(),
            acceptor: self.acceptor.clone(),
        }
    }
}

impl Listener for TestTlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (tcp, address) = self.tcp.accept().await.unwrap();
            if let Ok(tls) = self.acceptor.accept(tcp).await {
                return (tls, address);
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.tcp.local_addr()
    }
}

#[derive(Clone, Debug)]
pub struct ObservedRead {
    pub socket: usize,
    pub correlation: CorrelationId,
    pub request: ListOrganizationWorkspaces,
}

#[derive(Clone, Debug)]
pub struct ObservedWorkspaceCreate {
    pub socket: usize,
    pub correlation: CorrelationId,
    pub request: CreateOrganizationWorkspace,
}

pub struct ObservedApprovalCall {
    pub socket: usize,
    pub correlation: CorrelationId,
    pub request: CentralCall,
}

#[derive(Clone, Debug)]
pub struct ObservedAllowanceCall {
    pub socket: usize,
    pub correlation: CorrelationId,
    pub request: SetMachineWorkspaceAllowance,
}

pub struct SignInEvidence {
    pub refresh_attempts: usize,
    pub refreshes: usize,
    /// Refreshes that sent a rotated token again before its successor was used.
    pub replays: usize,
    /// CLI-token requests answered with a scripted refusal.
    pub rejected_mints: usize,
    pub mints: usize,
    pub recovery_mints: usize,
    pub upgrades: usize,
    pub refused_upgrades: Vec<u16>,
    pub closes: Vec<u16>,
    pub reads: Vec<ObservedRead>,
    pub workspace_creates: Vec<ObservedWorkspaceCreate>,
    pub approval_calls: Vec<ObservedApprovalCall>,
    pub allowance_calls: Vec<ObservedAllowanceCall>,
    /// Each ticket authority sync session a daemon subscription opened through the edge.
    pub ticket_subscriptions: Vec<workspace_ids::TicketAuthoritySyncId>,
    pub dropped_decisions: usize,
    /// The key of the login that is signed in now.
    login_key: Arc<LoginKey>,
    refresh_expected: String,
    refresh_predecessor: Option<String>,
    access_issued: Option<String>,
    used_proofs: HashSet<uuid::Uuid>,
    minted_bearers: HashSet<String>,
}

type ApprovalBearer = Box<dyn Fn(i64, usize) -> String + Send + Sync>;
type RewriteLogin = Box<dyn FnOnce(Value) -> ScriptedRefusal + Send>;

pub struct TestSignIn {
    clock: Arc<dyn RuntimeClock>,
    origin: String,
    central: Option<FixtureCentral>,
    signing: Arc<IssuerKey>,
    credential: Arc<FixtureCredential>,
    pub evidence: Mutex<SignInEvidence>,
    pub sockets: TaskTracker,
    person: FixturePerson,
    approval_bearer: Option<ApprovalBearer>,
    approval_fault: Mutex<Option<ApprovalRelayFault>>,
    refresh_gate: Mutex<Option<Arc<RefreshGate>>>,
    next_upgrade_refusal: Mutex<Option<StatusCode>>,
    next_refresh_refusal: Mutex<Option<ScriptedRefusal>>,
    next_login_rewrite: Mutex<Option<RewriteLogin>>,
    next_mint_refusals: Mutex<VecDeque<ScriptedRefusal>>,
    access_rejection_gate: Mutex<Option<Arc<RefreshGate>>>,
}

pub struct FixtureCentral {
    pub public_origin: String,
    pub upstream_origin: String,
}

pub struct ApprovalSignIn {
    pub relay: Arc<TestSignIn>,
    certificate: reqwest::Certificate,
    stop: CancellationToken,
    serving: JoinHandle<io::Result<()>>,
}

impl ApprovalSignIn {
    pub async fn start(
        clock: Arc<dyn RuntimeClock>,
        central_origin: String,
        person: FixturePerson,
        bearer: impl Fn(i64, usize) -> String + Send + Sync + 'static,
    ) -> Self {
        let (listener, certificate) =
            TestTlsListener::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
        let origin = format!("https://{}", listener.tcp.local_addr().unwrap());
        let central_listener = listener.loopback_peer().await;
        let central = FixtureCentral {
            public_origin: format!("https://{}", central_listener.tcp.local_addr().unwrap()),
            upstream_origin: central_origin,
        };
        let relay = TestSignIn::for_approvals(
            clock,
            origin,
            central,
            Arc::new(IssuerKey::generate()),
            FixtureCredential::new(),
            person,
            bearer,
        );
        let stop = CancellationToken::new();
        let shutdown = stop.clone();
        let routes = relay.router();
        let central_routes = relay.central_router();
        let central_stop = shutdown.clone();
        let serving = tokio::spawn(async move {
            tokio::try_join!(
                async {
                    axum::serve(listener, routes)
                        .with_graceful_shutdown(shutdown.cancelled_owned())
                        .await
                },
                async {
                    axum::serve(central_listener, central_routes)
                        .with_graceful_shutdown(central_stop.cancelled_owned())
                        .await
                },
            )
            .map(|_| ())
        });
        Self {
            relay,
            certificate,
            stop,
            serving,
        }
    }

    pub fn client(&self) -> crate::PersonLinkClient {
        self.relay.client(self.certificate.clone())
    }

    /// The login item that `client` uses.
    pub fn login_item(&self) -> Arc<FixtureCredential> {
        self.relay.credential.clone()
    }

    /// A client that reaches the login item through `store`.
    pub fn client_storing_through(
        &self,
        store: Arc<dyn FleetCredentialStore>,
    ) -> crate::PersonLinkClient {
        self.relay
            .client_storing_through(store, self.certificate.clone())
    }

    pub async fn close(self) {
        self.stop.cancel();
        self.serving.await.unwrap().unwrap();
        self.relay.sockets.close();
        self.relay.sockets.wait().await;
    }
}

#[derive(Default)]
pub struct RefreshGate {
    pub committed: Notify,
    pub release: Notify,
}

impl TestSignIn {
    pub fn new(
        clock: Arc<dyn RuntimeClock>,
        origin: String,
        central: Option<FixtureCentral>,
        signing: Arc<IssuerKey>,
        credential: Arc<FixtureCredential>,
        person: FixturePerson,
    ) -> Arc<Self> {
        Self::with_bearer(clock, origin, central, signing, credential, person, None)
    }

    pub fn for_approvals(
        clock: Arc<dyn RuntimeClock>,
        origin: String,
        central: FixtureCentral,
        signing: Arc<IssuerKey>,
        credential: Arc<FixtureCredential>,
        person: FixturePerson,
        bearer: impl Fn(i64, usize) -> String + Send + Sync + 'static,
    ) -> Arc<Self> {
        Self::with_bearer(
            clock,
            origin,
            Some(central),
            signing,
            credential,
            person,
            Some(Box::new(bearer)),
        )
    }

    fn with_bearer(
        clock: Arc<dyn RuntimeClock>,
        origin: String,
        central: Option<FixtureCentral>,
        signing: Arc<IssuerKey>,
        credential: Arc<FixtureCredential>,
        person: FixturePerson,
        approval_bearer: Option<ApprovalBearer>,
    ) -> Arc<Self> {
        let refresh_expected = credential.initial_refresh();
        let login_key = credential.initial_key.clone().unwrap();
        Arc::new(Self {
            clock,
            origin,
            central,
            signing,
            credential,
            evidence: Mutex::new(SignInEvidence {
                refresh_attempts: 0,
                refreshes: 0,
                replays: 0,
                rejected_mints: 0,
                mints: 0,
                recovery_mints: 0,
                upgrades: 0,
                refused_upgrades: Vec::new(),
                closes: Vec::new(),
                reads: Vec::new(),
                workspace_creates: Vec::new(),
                approval_calls: Vec::new(),
                allowance_calls: Vec::new(),
                ticket_subscriptions: Vec::new(),
                dropped_decisions: 0,
                login_key,
                refresh_expected,
                refresh_predecessor: None,
                access_issued: None,
                used_proofs: HashSet::new(),
                minted_bearers: HashSet::new(),
            }),
            sockets: TaskTracker::new(),
            person,
            approval_bearer,
            approval_fault: Mutex::new(None),
            refresh_gate: Mutex::new(None),
            next_upgrade_refusal: Mutex::new(None),
            next_refresh_refusal: Mutex::new(None),
            next_login_rewrite: Mutex::new(None),
            next_mint_refusals: Mutex::default(),
            access_rejection_gate: Mutex::new(None),
        })
    }

    pub fn router(self: &Arc<Self>) -> Router {
        Router::new()
            .route(TOKEN_PATH, post(refresh))
            .route(CLI_TOKEN_ROUTE, post(mint_cli_token))
            .route(
                "/api/fleet/organizations/{organization}/ws/tui-gateway-token",
                post(mint_cli_token),
            )
            .with_state(self.clone())
    }

    /// The fixture's Central endpoint observes frames and injects transport faults.
    pub fn central_router(self: &Arc<Self>) -> Router {
        Router::new()
            .route(CLI_SOCKET_ROUTE, get(upgrade_cli_socket))
            .with_state(self.clone())
    }

    pub fn refuse_next_upgrade(&self, status: StatusCode) {
        assert!(
            self.next_upgrade_refusal
                .lock()
                .unwrap()
                .replace(status)
                .is_none()
        );
    }

    /// The next refresh request gets `refusal` and rotates nothing.
    pub fn refuse_next_refresh(&self, refusal: impl Into<ScriptedRefusal>) {
        assert!(
            self.next_refresh_refusal
                .lock()
                .unwrap()
                .replace(refusal.into())
                .is_none()
        );
    }

    /// The next refresh rotates the login, and `rewrite` turns the new one into the answer.
    pub fn rewrite_next_refreshed_login(
        &self,
        rewrite: impl FnOnce(Value) -> ScriptedRefusal + Send + 'static,
    ) {
        *self.next_login_rewrite.lock().unwrap() = Some(Box::new(rewrite));
    }

    /// The next `count` CLI-token requests answer `401`, whatever access token they carry.
    pub fn reject_next_access_tokens(&self, count: usize) {
        self.refuse_next_mints(count, StatusCode::UNAUTHORIZED);
    }

    /// The next `count` CLI-token requests get `refusal`, whatever access token they carry.
    pub fn refuse_next_mints(&self, count: usize, refusal: impl Into<ScriptedRefusal>) {
        *self.next_mint_refusals.lock().unwrap() = vec![refusal.into(); count].into();
    }

    /// The next CLI-token request answers `401` once the gate is released.
    pub fn hold_next_access_rejection(&self) -> Arc<RefreshGate> {
        self.reject_next_access_tokens(1);
        let gate = Arc::new(RefreshGate::default());
        *self.access_rejection_gate.lock().unwrap() = Some(gate.clone());
        gate
    }

    /// Signs in again with a new key, as `codex-router central login` does, and returns the
    /// item to save. The earlier login and its key end. The access token lasts
    /// `access_seconds`.
    pub fn log_in_again(&self, access_seconds: i64) -> Vec<u8> {
        let now = self.clock.utc_now().timestamp();
        let login_key = LoginKey::generate();
        let mut claims = fleet_claims(self.person, &self.origin, now, &login_key.jkt);
        claims
            .as_object_mut()
            .unwrap()
            .insert("exp".to_owned(), json!(now + access_seconds));
        let access = self.signing.sign("at+jwt", &claims);
        let refresh = fresh_request_id(now);
        let item = json!({
            "state":"ready",
            "private_key":login_key.private_key,
            "refresh_token":refresh,
            "access":{"token":access, "expires_at_seconds":now + access_seconds},
        });
        let mut evidence = self.evidence.lock().unwrap();
        evidence.login_key = login_key;
        evidence.refresh_expected = refresh;
        evidence.refresh_predecessor = None;
        evidence.access_issued = Some(access);
        serde_json::to_vec(&item).unwrap()
    }

    pub fn rotation_saved(&self) -> bool {
        let evidence = self.evidence.lock().unwrap();
        self.credential.refresh_matches(&evidence.refresh_expected)
    }

    pub fn hold_next_refresh(&self) -> Arc<RefreshGate> {
        let gate = Arc::new(RefreshGate::default());
        *self.refresh_gate.lock().unwrap() = Some(gate.clone());
        gate
    }

    pub fn script_once(&self, fault: ApprovalRelayFault) {
        assert!(self.approval_fault.lock().unwrap().replace(fault).is_none());
    }

    pub fn client(&self, root: reqwest::Certificate) -> crate::PersonLinkClient {
        self.client_storing_through(self.credential.clone(), root)
    }

    fn client_storing_through(
        &self,
        store: Arc<dyn FleetCredentialStore>,
        root: reqwest::Certificate,
    ) -> crate::PersonLinkClient {
        let central = self.central.as_ref().unwrap();
        let target = crate::FleetTarget::from_json(
            &serde_json::to_vec(&json!({
                "issuer":self.origin, "organizationId":self.person.organization,
                "centralAdminAudience":ADMIN_AUDIENCE, "ownerFleetCliClientId":CLIENT_ID,
                "centralPublicOrigin":central.public_origin,
            }))
            .unwrap(),
        )
        .unwrap();
        crate::PersonLinkClient::with_trusted_root(target, store, self.clock.clone(), root).unwrap()
    }
}

#[derive(Deserialize)]
struct RefreshForm {
    grant_type: String,
    refresh_token: String,
    client_id: String,
    resource: String,
}

async fn refresh(
    State(signin): State<Arc<TestSignIn>>,
    headers: HeaderMap,
    Form(form): Form<RefreshForm>,
) -> Result<Json<Value>, ScriptedRefusal> {
    signin.evidence.lock().unwrap().refresh_attempts += 1;
    let scripted = signin.next_refresh_refusal.lock().unwrap().take();
    let answer = match scripted {
        Some(refusal) => Err(refusal),
        None => rotate(
            &signin,
            &mut signin.evidence.lock().unwrap(),
            &headers,
            &form,
        ),
    };
    let rewrite = signin.next_login_rewrite.lock().unwrap().take();
    let answer = match (answer, rewrite) {
        (Ok(Json(login)), Some(rewrite)) => Err(rewrite(login)),
        (answer, _) => answer,
    };
    let gate = signin.refresh_gate.lock().unwrap().take();
    if let Some(gate) = gate {
        gate.committed.notify_one();
        gate.release.notified().await;
    }
    answer
}

/// Rotates the login. A rotated token that is sent again gets the same successor until that
/// successor is used; after that, or when it was never issued, the grant is refused.
fn rotate(
    signin: &TestSignIn,
    evidence: &mut SignInEvidence,
    headers: &HeaderMap,
    form: &RefreshForm,
) -> Result<Json<Value>, ScriptedRefusal> {
    let now = signin.clock.utc_now().timestamp();
    let invalid = || ScriptedRefusal::naming(StatusCode::BAD_REQUEST, "invalid_dpop_proof");
    let proof = verify_dpop(
        header(headers, "dpop").ok_or_else(invalid)?,
        &evidence.login_key,
        "POST",
        &format!("{}{TOKEN_PATH}", signin.origin),
        now,
        None,
    )
    .ok_or_else(invalid)?;
    if form.grant_type != "refresh_token"
        || form.client_id != CLIENT_ID
        || form.resource != ADMIN_AUDIENCE
    {
        return Err(ScriptedRefusal::naming(
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ));
    }
    if !evidence.used_proofs.insert(proof) {
        return Err(invalid());
    }
    let replayed = evidence.refresh_predecessor.as_ref() == Some(&form.refresh_token);
    if !replayed && form.refresh_token != evidence.refresh_expected {
        return Err(ScriptedRefusal::naming(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
        ));
    }

    let mut claims = fleet_claims(signin.person, &signin.origin, now, &evidence.login_key.jkt);
    if signin.approval_bearer.is_some() {
        let claims = claims.as_object_mut().unwrap();
        claims.remove("second_factor_at");
        claims.remove("second_factor_method");
    }
    let access = signin.signing.sign("at+jwt", &claims);
    if replayed {
        evidence.replays += 1;
    } else {
        let successor = fresh_request_id(now);
        let used = std::mem::replace(&mut evidence.refresh_expected, successor);
        evidence.refresh_predecessor = Some(used);
        evidence.refreshes += 1;
    }
    evidence.access_issued = Some(access.clone());
    Ok(Json(json!({
        "access_token":access,"token_type":"DPoP","refresh_token":evidence.refresh_expected,
    })))
}

async fn mint_cli_token(
    uri: axum::http::Uri,
    State(signin): State<Arc<TestSignIn>>,
    Path(organization): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ScriptedRefusal> {
    let now = signin.clock.utc_now().timestamp();
    let invalid = StatusCode::UNAUTHORIZED;
    let scripted = signin.next_mint_refusals.lock().unwrap().pop_front();
    if let Some(refusal) = scripted {
        signin.evidence.lock().unwrap().rejected_mints += 1;
        let gate = signin.access_rejection_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.committed.notify_one();
            gate.release.notified().await;
        }
        return Err(refusal);
    }
    let gateway = uri.path().ends_with("/tui-gateway-token");
    let pin = if gateway {
        let machine = body
            .get("targetMachineId")
            .and_then(Value::as_str)
            .ok_or(StatusCode::BAD_REQUEST)?;
        if body != json!({"targetMachineId":machine}) {
            return Err(StatusCode::BAD_REQUEST.into());
        }
        Some(machine.to_owned())
    } else {
        None
    };
    let recovery = match body {
        _ if gateway => false,
        body if body == json!({}) => false,
        body if body == json!({"previousAttempt":"not-opened"}) => true,
        _ => return Err(StatusCode::BAD_REQUEST.into()),
    };
    if ["origin", "sec-fetch-site", "sec-fetch-mode"]
        .iter()
        .any(|name| headers.contains_key(*name))
    {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let token = header(&headers, "authorization")
        .and_then(|value| value.strip_prefix("DPoP "))
        .ok_or(invalid)?;
    let claims = signin.signing.read_access_token(token).ok_or(invalid)?;
    let login_key = signin.evidence.lock().unwrap().login_key.clone();
    let proof = verify_dpop(
        header(&headers, "dpop").ok_or(invalid)?,
        &login_key,
        "POST",
        &format!("{}{}", signin.origin, uri.path()),
        now,
        Some(token),
    )
    .ok_or(invalid)?;
    if organization != signin.person.organization
        || claims.get("token_profile").and_then(Value::as_str) != Some("person-fleet")
        || claims.pointer("/cnf/jkt").and_then(Value::as_str) != Some(login_key.jkt.as_str())
        || claims
            .get("exp")
            .and_then(Value::as_i64)
            .is_none_or(|expiry| expiry <= now)
        || headers.contains_key("cookie")
        || !signin.rotation_saved()
    {
        return Err(invalid.into());
    }
    {
        let mut evidence = signin.evidence.lock().unwrap();
        if evidence.access_issued.as_deref() != Some(token) || !evidence.used_proofs.insert(proof) {
            return Err(invalid.into());
        }
    }

    let central = signin
        .central
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let bearer = match &signin.approval_bearer {
        Some(bearer) => bearer(now, signin.evidence.lock().unwrap().upgrades + 1),
        None => {
            let mut claims =
                authority_claims(signin.person, &signin.origin, CLI_LINK_AUDIENCE, now);
            claims.as_object_mut().unwrap().extend([
                ("token_profile".to_owned(), json!("person-ws-cli")),
                ("sid".to_owned(), json!(signin.person.session)),
            ]);
            if let Some(machine) = pin {
                claims.as_object_mut().ok_or(invalid)?.extend([
                    ("token_profile".to_owned(), json!("person-ws-tui-gateway")),
                    ("target_machine_id".to_owned(), json!(machine)),
                ]);
            }
            signin.signing.sign("at+jwt", &claims)
        }
    };
    let mut evidence = signin.evidence.lock().unwrap();
    evidence.mints += 1;
    evidence.recovery_mints += usize::from(recovery);
    assert!(evidence.minted_bearers.insert(bearer.clone()));
    let public = central.public_origin.strip_prefix("https://").unwrap();
    Ok(Json(
        json!({"token":bearer, "url":format!("wss://{public}/v1/organizations/{organization}/ws/cli")}),
    ))
}

fn header<'headers>(headers: &'headers HeaderMap, name: &str) -> Option<&'headers str> {
    headers.get(name)?.to_str().ok()
}
