use super::super::workerd_host::{RemoteRuntime, WorkerdHost};
use central_link_client::{ClientAction, ClientEvent, ConnectionAttempt, LinkClient};
use central_link_protocol::{
    DataFrame, FrameDirection, LinkFrame, LinkRequest, LinkRequestBatch, ReplyPayload,
    RequestPayload, SessionRequestProof,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::fixture_link_reader::read_fixture_frame;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    session_link_scenarios::{SESSION_WORKSPACE, session_workspace_batch},
    signin_fixtures as signed,
    workspace_schema_fixture::{fixture_session_binding, registered_session_rows_with_hash},
};
use fleet_contracts::{
    DecideDeviceLogin, DecideMachineToken, DeviceLoginDecision, MachineTokenDecision,
};
use fleet_contracts::{ProvisionOrganization, ProvisionOrganizationResult};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use futures_util::SinkExt;
use reqwest_websocket::{CloseCode, Message, RequestBuilderExt, WebSocket};
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use workspace_ids::SessionRef;
use workspace_model::{Caller, WorkspaceId, WorkspaceRequest};

pub(super) const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000cf01";
pub(super) const MACHINE_ID: &str = "019f0000-0000-7000-8000-00000000cf02";
pub(super) const OTHER_ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000cf03";

pub(super) fn session_caller() -> Result<Caller> {
    Ok(Caller::Session(SessionRef {
        machine_id: MACHINE_ID.parse()?,
        session_id: "019f0000-0000-7000-8000-00000000cf07"
            .to_owned()
            .try_into()?,
    }))
}

pub(super) struct Fixture {
    pub lease_costs: std::sync::Mutex<std::collections::BTreeMap<&'static str, [u64; 2]>>,
    pub host: WorkerdHost,
    pub clock: Arc<ManualClock>,
    pub organization: OrganizationId,
    pub enrollment: EnrollmentId,
    pub token: String,
    pub client: reqwest::Client,
    keys: signed::SignInKeys,
    _plan_root: tempfile::TempDir,
    persistence: Option<PathBuf>,
    session_proof: tokio::sync::OnceCell<SessionRequestProof>,
}

impl Fixture {
    pub async fn new() -> Result<Self> {
        Self::open(true, false, false).await
    }

    /// The production dispatcher, with the machine allowed to use
    /// the conformance session workspace, so its sessions can register (R48).
    pub async fn with_production_dispatcher() -> Result<Self> {
        Self::open_seeded_production(false).await
    }

    pub(super) async fn with_persistent_production_dispatcher() -> Result<Self> {
        Self::open_seeded_production(true).await
    }

    async fn open_seeded_production(persistent: bool) -> Result<Self> {
        let fixture = Self::open(false, false, persistent).await?;
        let seeded = fixture
            .runtime()
            .run_batch(session_workspace_batch(MACHINE_ID))
            .await?;
        if !matches!(seeded, BatchOutcome::Applied { .. }) {
            return Err("the session workspace was not seeded".into());
        }
        Ok(fixture)
    }

    /// The production dispatcher with an empty workspace directory, for tests
    /// that seed the machine's exact workspaces themselves.
    pub async fn with_production_dispatcher_and_empty_directory() -> Result<Self> {
        Self::open(false, false, false).await
    }

    pub(super) async fn with_private_keys_probe() -> Result<Self> {
        Self::open(false, true, false).await
    }

    async fn open(
        fixture_link_calls: bool,
        private_keys_probe: bool,
        persistent: bool,
    ) -> Result<Self> {
        let keys = signed::SignInKeys::start().await?;
        let (host, clock, root, persistence) = open_sign_in_runtime(
            Some(&keys.url),
            fixture_link_calls,
            private_keys_probe,
            persistent,
        )
        .await?;
        let client = crate::workspace_requests::support::http_client_builder()
            .no_proxy()
            .build()?;
        let organization = ORGANIZATION.to_owned().try_into()?;
        let provision = ProvisionOrganization {
            organization_id: organization,
            organization_statement: signed::stamp(ORGANIZATION, signed::NOW_SECONDS)?.try_into()?,
        };
        let provision_result: Result<ProvisionOrganizationResult> = post(
            &host,
            &client,
            "/internal/organization-provisioning",
            &provision,
        )
        .await;
        if private_keys_probe {
            host.assert_jwks_requests(1).await?;
        }
        provision_result?;
        let enrollment = approve(
            &host,
            &client,
            "019f0000-0000-7000-8000-00000000cf05",
            signed::NOW_SECONDS,
        )
        .await?;
        let grant = grant(&host, &client, &enrollment).await?;
        let MachineTokenDecision::Grant {
            machine_id,
            enrollment_id,
            grant_expires_at,
            decided_at,
            ..
        } = grant
        else {
            return Err("real machine token grant refused".into());
        };
        if machine_id.as_str() != MACHINE_ID
            || enrollment_id != enrollment
            || decided_at.0 != signed::NOW_SECONDS
            || grant_expires_at.0 != signed::NOW_SECONDS + 600
        {
            return Err("real machine grant does not match the approved fixture contract".into());
        }
        let token = signed::machine_token(
            ORGANIZATION,
            MACHINE_ID,
            enrollment.as_str(),
            signed::NOW_SECONDS,
            grant_expires_at.0,
        )?;
        Ok(Self {
            lease_costs: Default::default(),
            host,
            clock,
            organization: provision.organization_id,
            enrollment,
            token,
            client,
            keys,
            _plan_root: root,
            persistence,
            session_proof: tokio::sync::OnceCell::new(),
        })
    }

    /// The sign-in plan the host was started with.
    pub(super) fn plan(&self) -> PathBuf {
        self._plan_root.path().join(SIGN_IN_PLAN)
    }

    /// The persistent fixture's store directory, which outlives its host.
    pub(super) fn persistence(&self) -> Option<&Path> {
        self.persistence.as_deref()
    }

    pub fn link_url(&self, organization: &str) -> String {
        format!(
            "{}/v1/organizations/{organization}/link",
            self.host.public_origin()
        )
    }

    /// The sign-in key server this Worker fetches its key set from.
    pub fn keys(&self) -> &signed::SignInKeys {
        &self.keys
    }

    pub fn runtime(&self) -> Arc<RemoteRuntime> {
        self.host.cold_runtime(&self.organization)
    }

    pub async fn allow_workspace(&self, workspace: &WorkspaceId) -> Result<()> {
        // This is an allowance precondition, not proof of an admin authorization journey.
        let mut workspaces = vec![workspace.as_str()];
        if self.session_proof.get().is_some() {
            workspaces.push(SESSION_WORKSPACE);
        }
        let result = self
            .runtime()
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql: collaboration_central_conformance::REPLACE_FIXTURE_ALLOWANCES_SQL,
                        args: vec![
                            SqlValue::Text(serde_json::to_string(&workspaces)?),
                            SqlValue::Text(MACHINE_ID.into()),
                        ],
                    },
                    expect: RowExpectation::AtLeastOne,
                }],
                alarm: AlarmUpdate::Unchanged,
            })
            .await?;
        if !matches!(result, BatchOutcome::Applied { .. }) {
            return Err("fixture allowance precondition failed".into());
        }
        Ok(())
    }

    pub async fn close(self) -> Result<()> {
        self.host.close().await;
        self.keys.shutdown().await
    }
}

pub(super) async fn open_sign_in(
    fixture_url: Option<&str>,
    fixture_link_calls: bool,
    private_keys_probe: bool,
) -> Result<(WorkerdHost, Arc<ManualClock>, tempfile::TempDir)> {
    let (host, clock, root, _) =
        open_sign_in_runtime(fixture_url, fixture_link_calls, private_keys_probe, false).await?;
    Ok((host, clock, root))
}

const SIGN_IN_PLAN: &str = "sign-in-plan.json";

async fn open_sign_in_runtime(
    fixture_url: Option<&str>,
    fixture_link_calls: bool,
    private_keys_probe: bool,
    persistent: bool,
) -> Result<(
    WorkerdHost,
    Arc<ManualClock>,
    tempfile::TempDir,
    Option<PathBuf>,
)> {
    let root = tempfile::Builder::new()
        .prefix("c2-machine-link-")
        .tempdir()?;
    let plan = root.path().join(SIGN_IN_PLAN);
    let mut settings = json!({"textBindings":{
        "CENTRAL_SIGN_IN_ISSUER":signed::ISSUER,"CENTRAL_SIGN_IN_AUDIENCE":signed::AUDIENCE,
        "CENTRAL_MACHINE_AUDIENCE":signed::MACHINE_AUDIENCE,
        "CENTRAL_ADMIN_AUDIENCE":signed::ADMIN_AUDIENCE,"CENTRAL_WEB_LINK_AUDIENCE":signed::WEB_LINK_AUDIENCE,"CENTRAL_CLI_LINK_AUDIENCE":signed::CLI_LINK_AUDIENCE,"CENTRAL_ALLOWED_WEB_ORIGIN":signed::ALLOWED_WEB_ORIGIN,"CENTRAL_PUBLIC_ORIGIN":signed::PUBLIC_ORIGIN,
        "CENTRAL_SIGN_IN_SERVICE_ID":"019f0000-0000-7000-8000-00000000cf04",
        "TEST_SUPPORT_LINK_CALLS":if fixture_link_calls { "legacy" } else { "production" }
    }});
    if let Some(fixture_url) = fixture_url {
        settings["jwksFixtureUrl"] = json!(fixture_url);
    }
    if private_keys_probe {
        // The trap can validate stamp-b. The distinct stamp-a key is private only.
        settings["publicTrapJwks"] = signed::published_keys_except(&["stamp-a".to_owned()])?;
        if std::env::var_os("CODEX_ROUTER_TEST_LEGACY_JWKS_URL").is_some() {
            // Supply the old setting solely when running the explicit wrong-build check.
            settings["textBindings"]["CENTRAL_SIGN_IN_JWKS_URL"] =
                json!("https://public-keys.invalid/api/auth/jwks");
        }
    }
    std::fs::write(&plan, serde_json::to_vec(&settings)?)?;
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(
        signed::NOW_SECONDS * 1000,
    ))?);
    let (host, persistence) = if persistent {
        let storage = tempfile::Builder::new()
            .prefix("storage-")
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir_in(root.path())?;
        let persistence = storage.keep().canonicalize()?;
        (
            WorkerdHost::open_persistent_c2(clock.clone(), &plan, persistence.clone()).await?,
            Some(persistence),
        )
    } else {
        (WorkerdHost::open_c2(clock.clone(), &plan).await?, None)
    };
    Ok((host, clock, root, persistence))
}

pub(super) async fn post<Answer: DeserializeOwned>(
    host: &WorkerdHost,
    client: &reqwest::Client,
    path: &str,
    body: &impl Serialize,
) -> Result<Answer> {
    let response = client
        .post(format!("{}{path}", host.signin_origin()))
        .json(body)
        .send()
        .await?;
    if response.status().as_u16() != 200
        || response
            .headers()
            .get("x-collaboration-central-entry")
            .is_none_or(|value| value != "collaboration-central-link-entry")
    {
        return Err("real private sign-in route refused the fixture request".into());
    }
    Ok(response.json().await?)
}

pub(super) async fn approve(
    host: &WorkerdHost,
    client: &reqwest::Client,
    request_id: &str,
    now: i64,
) -> Result<EnrollmentId> {
    approve_machine(host, client, MACHINE_ID, request_id, now).await
}

pub(super) async fn approve_machine(
    host: &WorkerdHost,
    client: &reqwest::Client,
    machine_id: &str,
    request_id: &str,
    now: i64,
) -> Result<EnrollmentId> {
    let request: DecideDeviceLogin = serde_json::from_value(json!({
        "organizationId":ORGANIZATION,"approver":signed::OWNER,"permissionChecked":"machine:enroll",
        "requestId":request_id,"machineId":machine_id,"label":"Hibernating machine",
        "allowedWorkspaces":[],"approverSecondFactorAt":now-60,"codeExpiresAt":now+600,
    }))?;
    match post(host, client, "/internal/device-login-decisions", &request).await? {
        DeviceLoginDecision::Approved { enrollment_id, .. } => Ok(enrollment_id),
        DeviceLoginDecision::Refused { .. } => Err("real device-login decision refused".into()),
    }
}

pub(super) async fn grant(
    host: &WorkerdHost,
    client: &reqwest::Client,
    enrollment: &EnrollmentId,
) -> Result<MachineTokenDecision> {
    let request: DecideMachineToken = serde_json::from_value(json!({
        "organizationId":ORGANIZATION,"enrollmentId":enrollment,"clientId":enrollment,
    }))?;
    post(host, client, "/internal/machine-token-decisions", &request).await
}

pub(super) struct ConnectedLink {
    pub socket: WebSocket,
    pub welcome: DataFrame,
    client: LinkClient,
    attempt: ConnectionAttempt,
    session_proof: Option<(SessionRef, SessionRequestProof)>,
}

pub(super) struct Exchange {
    pub request: DataFrame,
    pub reply: DataFrame,
}

impl ConnectedLink {
    pub async fn open(fixture: &Fixture) -> Result<Self> {
        let mut client = LinkClient::new(MACHINE_ID.parse()?, fixture.clock.clone());
        let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
            return Err("ordinary client did not start a connection".into());
        };
        client.dial_started(&attempt)?;
        let mut socket = fixture
            .client
            .get(fixture.link_url(ORGANIZATION))
            .bearer_auth(&fixture.token)
            .header(
                central_link_protocol::MAC_VOCABULARY_HEADER,
                central_link_protocol::MacVocabulary::CURRENT.header_value(),
            )
            .upgrade()
            .send()
            .await?
            .into_websocket()
            .await?;
        let welcome = receive(&mut socket).await?;
        if !matches!(
            client.receive(&attempt, LinkFrame::Data(welcome.clone()))?,
            ClientEvent::Welcomed { .. }
        ) {
            return Err("ordinary client did not accept Welcome".into());
        }
        client.ready(&attempt)?;
        Ok(Self {
            socket,
            welcome,
            client,
            attempt,
            session_proof: None,
        })
    }

    /// Open an ordinary request fixture. A reconnect keeps the same session binding.
    pub async fn open_with_session(fixture: &Fixture) -> Result<Self> {
        let mut link = Self::open(fixture).await?;
        let Caller::Session(address) = session_caller()? else {
            return Err("ordinary request fixture caller must be a session".into());
        };
        let proof = fixture
            .session_proof
            .get_or_try_init(|| async {
                let store = fixture.runtime();
                collaboration_central_conformance::machine_link_boundary::register_mail_session(
                    &mut link.socket,
                    &fixture.organization,
                    &address,
                    async |statement| store.read(statement).await,
                    async |batch| store.run_batch(batch).await,
                )
                .await
            })
            .await?
            .clone();
        link.session_proof = Some((address, proof));
        Ok(link)
    }

    fn attach_proof(&self, request: Box<LinkRequest>) -> Box<LinkRequest> {
        match &self.session_proof {
            Some((address, proof)) if matches!(request.caller(), Caller::Session(claimed) if claimed == address) => {
                Box::new(request.with_session_proof(proof.clone()))
            }
            _ => request,
        }
    }

    /// The hibernation witness counts socket handlers, so seed its already registered caller.
    pub async fn open_with_seeded_session(fixture: &Fixture) -> Result<Self> {
        let mut link = Self::open(fixture).await?;
        let Caller::Session(address) = session_caller()? else {
            return Err("ordinary request fixture caller must be a session".into());
        };
        let now = fixture.clock.utc_now();
        let actor = signed::fresh_request_id(now.timestamp())?.parse()?;
        let (proof, hash) = fixture_session_binding(actor);
        let mut batch = session_workspace_batch(address.machine_id.as_str());
        batch.statements.extend(registered_session_rows_with_hash(
            &proof.central_session_id,
            &address,
            &fixture.enrollment,
            &SESSION_WORKSPACE.parse()?,
            now,
            &hash,
        ));
        if !matches!(
            fixture.runtime().run_batch(batch).await?,
            BatchOutcome::Applied { .. }
        ) {
            return Err("hibernation session fixture was refused".into());
        }
        fixture.session_proof.set(proof.clone())?;
        link.session_proof = Some((address, proof));
        Ok(link)
    }

    pub fn proof(&self) -> Option<SessionRequestProof> {
        self.session_proof.as_ref().map(|(_, proof)| proof.clone())
    }

    pub async fn call(&mut self, request: WorkspaceRequest) -> Result<Exchange> {
        self.call_as(session_caller()?, request).await
    }

    pub fn request_as(&mut self, caller: Caller, request: WorkspaceRequest) -> Result<DataFrame> {
        match self
            .client
            .begin_request(caller, RequestPayload::Workspace(request))?
        {
            LinkFrame::Data(DataFrame::Request { request }) => Ok(DataFrame::Request {
                request: self.attach_proof(request),
            }),
            _ => Err("ordinary client produced a non-request frame".into()),
        }
    }

    pub async fn call_as(&mut self, caller: Caller, request: WorkspaceRequest) -> Result<Exchange> {
        let frame = self.request_as(caller, request)?;
        self.exchange(frame).await
    }

    pub async fn exchange(&mut self, request: DataFrame) -> Result<Exchange> {
        send(&mut self.socket, &request).await?;
        let reply = receive(&mut self.socket).await?;
        let ClientEvent::Reply {
            correlation_id,
            result: ReplyPayload::Workspace(_),
        } = self
            .client
            .receive(&self.attempt, LinkFrame::Data(reply.clone()))?
        else {
            return Err("ordinary client did not receive a Workspace reply".into());
        };
        let DataFrame::Request { request: original } = &request else {
            return Err("expected Request".into());
        };
        if &correlation_id != original.correlation_id() {
            return Err("reply correlation changed".into());
        }
        Ok(Exchange { request, reply })
    }

    pub async fn batch(
        &mut self,
        payloads: Vec<RequestPayload>,
    ) -> Result<(DataFrame, Vec<DataFrame>)> {
        let mut members = Vec::new();
        for payload in payloads {
            let LinkFrame::Data(DataFrame::Request { request }) =
                self.client.begin_request(session_caller()?, payload)?
            else {
                return Err("ordinary client produced a non-request batch member".into());
            };
            members.push(*self.attach_proof(request));
        }
        let request = DataFrame::Batch {
            requests: LinkRequestBatch::new(members)?,
        };
        send(&mut self.socket, &request).await?;
        let DataFrame::Batch { requests } = &request else {
            return Err("expected Batch".into());
        };
        let mut replies = Vec::new();
        for member in requests.requests() {
            let reply = receive(&mut self.socket).await?;
            let ClientEvent::Reply { correlation_id, .. } = self
                .client
                .receive(&self.attempt, LinkFrame::Data(reply.clone()))?
            else {
                return Err("ordinary client did not accept an independent batch Reply".into());
            };
            if &correlation_id != member.correlation_id() {
                return Err("batch Replies changed frame order or correlation".into());
            }
            replies.push(reply);
        }
        Ok((request, replies))
    }

    pub async fn close(self) -> Result<()> {
        self.socket.close(CloseCode::Normal, None).await?;
        Ok(())
    }
}

pub(super) async fn send(socket: &mut WebSocket, frame: &DataFrame) -> Result<()> {
    let text = central_link_protocol::encode_text(
        &LinkFrame::Data(frame.clone()),
        FrameDirection::ToCentral,
    )?;
    socket.send(Message::Text(text)).await?;
    Ok(())
}

pub(super) async fn receive(socket: &mut WebSocket) -> Result<DataFrame> {
    let message = read_fixture_frame(socket, "fixture link frame")
        .await?
        .ok_or("machine link ended before Reply")??;
    let Message::Text(text) = message else {
        return Err("machine link returned a non-text frame".into());
    };
    match central_link_protocol::decode_text(&text, FrameDirection::ToRouter)? {
        LinkFrame::Data(frame) => Ok(frame),
        _ => Err("machine link returned an unexpected heartbeat".into()),
    }
}
