use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
pub(super) use collaboration_central_conformance::signin_fixtures as signed;
pub(super) type Result<TValue = ()> = collaboration_central_conformance::ConformanceResult<TValue>;
use collaboration_central_core::{SignInTrustSettings, WorkspaceRuntime};
use collaboration_central_tokio::{
    ObjectStorage, OrganizationSignInLink, TokioWorkspaceHost, TokioWorkspaceStores,
};
use fleet_identity_protocol::OrganizationId;
use router_clock::GatedClock;
use runtime_primitives::SyncTime;
use serde_json::{Value, json};
use std::sync::Arc;
pub(super) const A: &str = signed::ORGANIZATION;
pub(super) const B: &str = "019f0000-0000-7000-8000-00000000b2b1";
pub(super) const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000b301";
pub(super) const INSTALLATION: &str = "019f0000-0000-7000-8000-00000000b303";
pub(super) const ENROLLMENT: &str = "019f0000-0000-7000-8000-00000000b304";
pub(super) const PROVISION: &str = "/internal/organization-provisioning";
pub(super) const DIGEST: &str = "/internal/organization-statement-digest";
pub(super) const REVISIONS: &str = "/internal/organization-authorization-revisions";
pub(super) type Runtime = WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>;

pub(super) fn org(value: &str) -> Result<OrganizationId> {
    Ok(value.to_owned().try_into()?)
}
pub(super) fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}
pub(super) fn number(value: i64) -> Result<SqlValue> {
    Ok(SqlValue::Integer(value.try_into()?))
}
pub(super) fn provision_body(organization: &str, statement: &str) -> Value {
    json!({"organizationId":organization,"organizationStatement":statement})
}
pub(super) fn organization_floor(organization: &str, revision: i64, state: &str) -> Value {
    json!({"kind":"organization","organizationId":organization,"revision":revision,"state":state,"permissionPolicyDigest":signed::POLICY})
}
pub(super) fn person_floor(
    organization: &str,
    person: &str,
    subject: &str,
    revision: i64,
    state: &str,
) -> Value {
    json!({"kind":"person","organizationId":organization,"personId":person,"subjectId":subject,"revision":revision,"state":state})
}

pub(super) struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}
impl Reply {
    pub fn value(&self) -> Result<Value> {
        Ok(serde_json::from_slice(&self.body)?)
    }
}

pub(super) struct Fixture {
    pub root: tempfile::TempDir,
    pub clock: Arc<GatedClock>,
    pub host: Arc<TokioWorkspaceHost>,
    pub keys: signed::SignInKeys,
    pub socket: std::path::PathBuf,
    pub(super) client: reqwest::Client,
    link: Option<OrganizationSignInLink>,
}
impl Fixture {
    pub async fn new() -> Result<Self> {
        Self::new_with_issuer(signed::ISSUER).await
    }
    pub async fn new_with_issuer(issuer: &str) -> Result<Self> {
        // Keeps the socket path under `SUN_LEN` when `TMPDIR` is deep.
        let root = collaboration_central_tokio::test_support::socket_root()?;
        Self::open_signin_store(root, issuer).await
    }
    pub async fn open_signin_store(root: tempfile::TempDir, issuer: &str) -> Result<Self> {
        let clock = Arc::new(GatedClock::starting_at(SyncTime::from_unix_millis(
            signed::NOW_SECONDS * 1000,
        ))?);
        let keys = signed::SignInKeys::start().await?;
        let socket = root
            .path()
            .join(collaboration_central_tokio::test_support::SIGNIN_SOCKET);
        let mut trust = settings(&keys.url)?;
        trust.issuer = issuer.to_owned();
        let host = Arc::new(
            TokioWorkspaceHost::open_with_signin(root.path(), clock.clone(), trust).await?,
        );
        let schema = host.central(&org(A)?).await?.runtime().statement_host().read(Statement { sql: "SELECT name FROM sqlite_schema WHERE type='table' AND name='machine_credentials'", args: vec![] }).await?;
        if !schema.rows.is_empty() {
            return Err("modern credential schema must be absent".into());
        }
        let link = OrganizationSignInLink::start(host.clone(), &socket)?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .unix_socket(socket.clone())
            .build()?;
        Ok(Self {
            root,
            clock,
            host,
            keys,
            socket,
            client,
            link: Some(link),
        })
    }
    pub async fn post(&self, path: &str, body: &Value) -> Result<Reply> {
        post(&self.client, path, serde_json::to_string(body)?, vec![]).await
    }
    pub fn clock_time(&self) -> i64 {
        use runtime_primitives::Clock;
        self.clock.now().unix_millis().div_euclid(1000)
    }
    pub async fn provision(&self, organization: &str, statement: &str) -> Result<Reply> {
        self.post(PROVISION, &provision_body(organization, statement))
            .await
    }
    pub async fn digest(&self, organization: &str) -> Result<Reply> {
        self.post(DIGEST, &json!({"organizationId":organization}))
            .await
    }
    pub async fn runtime(&self, organization: &str) -> Result<Arc<Runtime>> {
        Ok(self.host.central(&org(organization)?).await?)
    }
    pub async fn rows(
        &self,
        organization: &str,
        sql: &'static str,
        args: Vec<SqlValue>,
    ) -> Result<Vec<Vec<SqlValue>>> {
        Ok(self
            .runtime(organization)
            .await?
            .runtime()
            .statement_host()
            .read(Statement { sql, args })
            .await?
            .rows)
    }
    pub async fn apply(
        &self,
        organization: &str,
        sql: &'static str,
        args: Vec<SqlValue>,
    ) -> Result {
        let outcome = self
            .runtime(organization)
            .await?
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement { sql, args },
                    expect: RowExpectation::Any,
                }],
                alarm: AlarmUpdate::Unchanged,
            })
            .await?;
        if !matches!(outcome, BatchOutcome::Applied { .. }) {
            return Err("fixture batch refused".into());
        }
        Ok(())
    }
    pub async fn snapshot(&self) -> Result<(Vec<Vec<SqlValue>>, Vec<Vec<SqlValue>>)> {
        Ok((self.rows(A,"SELECT id,organization_statement,created_at,updated_at FROM signin_organization_identity ORDER BY id",vec![]).await?,self.rows(A,"SELECT id,request_id,kind,origin,actor_person_id,permission_checked,target_id,created_at,updated_at FROM signin_change_records ORDER BY id",vec![]).await?))
    }
    /// Return the exact compact sent to Central. Signing the same claims again changes the digest.
    pub async fn ready(&self) -> Result<String> {
        let statement = signed::stamp(A, signed::NOW_SECONDS)?;
        if self.provision(A, &statement).await?.status != 200 {
            return Err("fixture provisioning refused".into());
        }
        for floor in [
            organization_floor(A, 3, "active"),
            person_floor(A, signed::OWNER, signed::OWNER_SUBJECT, 4, "active"),
            person_floor(A, signed::MEMBER, signed::MEMBER_SUBJECT, 1, "active"),
        ] {
            if self.post(REVISIONS, &floor).await?.status != 200 {
                return Err("fixture floor refused".into());
            }
        }
        Ok(statement)
    }
    pub async fn reopen(&mut self) -> Result {
        if let Some(link) = self.link.take() {
            link.shutdown().await?;
        }
        self.host.close().await;
        self.host = Arc::new(
            TokioWorkspaceHost::open_with_signin(
                self.root.path(),
                self.clock.clone(),
                settings(&self.keys.url)?,
            )
            .await?,
        );
        self.link = Some(OrganizationSignInLink::start(
            self.host.clone(),
            &self.socket,
        )?);
        self.client = reqwest::Client::builder()
            .no_proxy()
            .unix_socket(self.socket.clone())
            .build()?;
        Ok(())
    }
    pub fn client(&self) -> reqwest::Client {
        self.client.clone()
    }
    pub async fn close(mut self) -> Result {
        if let Some(link) = self.link.take() {
            link.shutdown().await?;
        }
        self.host.close().await;
        self.keys.shutdown().await?;
        Ok(())
    }
    pub async fn machine_caller(
        &self,
        session: &str,
    ) -> Result<collaboration_central_core::WorkspaceCaller> {
        let token = signed::machine_token(
            A,
            INSTALLATION,
            ENROLLMENT,
            self.clock_time(),
            self.clock_time() + 600,
        )?;
        let owner = self.runtime(A).await?;
        let connection = owner
            .admit_machine_connection(&token)
            .await?
            .map_err(|_| "machine fixture admission refused")?;
        let address = workspace_ids::SessionRef {
            machine_id: INSTALLATION.to_owned().try_into()?,
            session_id: session.to_owned().try_into()?,
        };
        let runtime = owner.runtime();
        let store = runtime.statement_host();
        let unbound = store.read(central_storage::Statement {
            sql: "SELECT workspace_id FROM directory_workspaces WHERE state='active' AND NOT EXISTS (SELECT 1 FROM actor_machine_sessions WHERE current_machine_id=? AND current_agent_session_id=?) ORDER BY created_at,workspace_id LIMIT 1",
            args: vec![central_storage::SqlValue::Text(address.machine_id.to_string()), central_storage::SqlValue::Text(address.session_id.to_string())],
        }).await?;
        if let [row] = unbound.rows.as_slice() {
            let [central_storage::SqlValue::Text(workspace)] = row.as_slice() else {
                return Err("invalid fixture workspace row".into());
            };
            let statements = collaboration_central_conformance::workspace_schema_fixture::registered_session_rows(
                &runtime.mint()?, &address, connection.enrollment_id(), &workspace.parse()?, runtime.now()?,
            );
            let saved = store
                .run_batch(central_storage::StatementBatch {
                    statements: statements.into(),
                    alarm: central_storage::AlarmUpdate::Unchanged,
                })
                .await?;
            if !matches!(saved, central_storage::BatchOutcome::Applied { .. }) {
                return Err("canonical session fixture was refused".into());
            }
        }
        Ok(collaboration_central_core::WorkspaceCaller::new(
            connection,
            workspace_model::Caller::Session(address),
        )
        .map_err(|_| "machine fixture caller refused")?)
    }
    pub async fn seed_pending_wake(
        &self,
        session: &str,
    ) -> Result<(workspace_ids::WakeId, workspace_model::Timestamp)> {
        use router_clock::RuntimeClock;
        let now = self.clock.utc_now();
        let due = chrono::DateTime::from_timestamp((now.timestamp().div_euclid(300) + 1) * 300, 0)
            .ok_or("wake grid out of range")?;
        let wake: workspace_ids::WakeId = "019f0000-0000-7000-8000-00000000b306"
            .to_owned()
            .try_into()?;
        let target = workspace_ids::SessionRef {
            machine_id: INSTALLATION.to_owned().try_into()?,
            session_id: session.to_owned().try_into()?,
        };
        let outcome = self.runtime(A).await?.runtime().statement_host().run_batch(StatementBatch {
            statements: vec![
                GuardedStatement {
                    statement: Statement {
                        sql: "INSERT INTO automation_wakes(wake_id,target,due_at,text,state,created_at,updated_at) VALUES (?,?,?,?,'active',?,?)",
                        args: vec![text(&wake),text(serde_json::to_string(&target)?),text(due.to_rfc3339_opts(chrono::SecondsFormat::Millis,true)),text(serde_json::to_string("pending before first stamp")?),text(now.to_rfc3339_opts(chrono::SecondsFormat::Millis,true)),text(now.to_rfc3339_opts(chrono::SecondsFormat::Millis,true))],
                    },
                    expect: RowExpectation::Exactly(1),
                },
                crate::storage_support::fixture_due_item(fleet_engine::DueKind::WakeTimer, wake.to_string(), due, now),
            ],
            alarm: AlarmUpdate::Unchanged,
        }).await?;
        assert!(matches!(outcome, BatchOutcome::Applied { .. }));
        Ok((wake, due))
    }
    pub async fn seed_machine(&self) -> Result {
        self.apply(A,"INSERT INTO login_machines(machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?,'existing machine','enrolled',1,'2030-03-17T17:46:40Z','2030-03-17T17:46:40Z')",vec![text(INSTALLATION)]).await?;
        self.apply(A,"INSERT INTO login_machine_approvals(approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,last_grant_at,created_at,updated_at) VALUES (?,?,?,'existing machine','[]','enrolled',?,'machine:enroll',0,'2030-03-17T17:46:40Z',?,'2030-03-17T17:46:40Z','2030-03-17T17:46:40Z','2030-03-17T17:46:40Z')",vec![text(ENROLLMENT),text("019f0000-0000-7000-8000-00000000b305"),text(INSTALLATION),text(signed::OWNER),text(ENROLLMENT)]).await
    }
}
pub(super) async fn post(
    client: &reqwest::Client,
    path: &str,
    body: String,
    headers: Vec<(&'static str, String)>,
) -> Result<Reply> {
    let mut request = client
        .post(format!("http://central.local{path}"))
        .header("content-type", "application/json")
        .body(body);
    for (name, value) in headers {
        request = request.header(name, value)
    }
    let response = request.send().await?;
    Ok(Reply {
        status: response.status().as_u16(),
        body: response.bytes().await?.to_vec(),
    })
}
/// Sign-in trust for a host this test opens. The host's key client needs the
/// process TLS provider every entry installs first, so it is installed here.
pub(super) fn settings(url: &str) -> Result<SignInTrustSettings> {
    collaboration_central_tokio::test_support::install_tls_provider()?;
    Ok(SignInTrustSettings {
        issuer: signed::ISSUER.into(),
        audience: signed::AUDIENCE.into(),
        admin_audience: signed::ADMIN_AUDIENCE.into(),
        web_link_audience: signed::WEB_LINK_AUDIENCE.into(),
        cli_link_audience: signed::CLI_LINK_AUDIENCE.into(),
        allowed_web_origin: signed::ALLOWED_WEB_ORIGIN.into(),
        machine_audience: signed::MACHINE_AUDIENCE.into(),
        public_origin: signed::PUBLIC_ORIGIN.into(),
        jwks_url: url.into(),
        service_id: Some(
            "019f0000-0000-7000-8000-00000000d200"
                .to_owned()
                .try_into()?,
        ),
    })
}

/// The public machine and person links on a loopback listener over this
/// fixture's host, for cases that need the person link's typed calls.
pub(super) struct PublicLink {
    pub(super) origin: String,
    link: collaboration_central_tokio::WorkspaceLink,
    shutdown: tokio_util::sync::CancellationToken,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}
impl PublicLink {
    pub async fn start(host: &Arc<TokioWorkspaceHost>) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let origin = format!("http://{}", listener.local_addr()?);
        let link = collaboration_central_tokio::WorkspaceLink::new(host.clone());
        let router = link.router();
        let shutdown = tokio_util::sync::CancellationToken::new();
        let stopped = shutdown.clone();
        let task = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(stopped.cancelled_owned())
                .await
        });
        Ok(Self {
            origin,
            link,
            shutdown,
            task,
        })
    }
    pub fn machine_url(&self, organization: &str) -> String {
        format!("{}/v1/organizations/{organization}/link", self.origin)
    }
    pub fn person_url(&self, organization: &str) -> String {
        format!("{}/v1/organizations/{organization}/ws/web", self.origin)
    }
    pub async fn close(self) -> Result {
        self.link.begin_shutdown();
        self.shutdown.cancel();
        self.task.await??;
        self.link.shutdown().await;
        Ok(())
    }
}

/// Person-link calls by a signed person, with the token issued at the fixture clock.
impl Fixture {
    /// The status of a person-link upgrade by `person`; 101 when admitted.
    pub async fn person_upgrade_status(&self, person: &signed::Person) -> Result<u16> {
        let bearer = signed::person_link::person_link_bearer(person, self.clock_time(), 100, 140)?;
        let public = PublicLink::start(&self.host).await?;
        let response = signed::person_link::upgrade_request(
            &reqwest::Client::builder().no_proxy().build()?,
            &public.person_url(&person.organization),
            &bearer,
        )?
        .send()
        .await;
        public.close().await?;
        Ok(response?.status().as_u16())
    }

    /// One typed call on a fresh person link; returns the call's `result`.
    pub async fn person_call(
        &self,
        person: &signed::Person,
        call: &str,
        body: Value,
    ) -> Result<Value> {
        self.person_call_task(person, call, body)?.await?
    }

    /// As `person_call`, already running, so a case can hold it at a pause point.
    pub fn person_call_task(
        &self,
        person: &signed::Person,
        call: &str,
        body: Value,
    ) -> Result<tokio::task::JoinHandle<Result<Value>>> {
        let bearer = signed::person_link::person_link_bearer(person, self.clock_time(), 100, 140)?;
        Ok(tokio::spawn(person_call_on(
            self.host.clone(),
            bearer,
            person.organization.clone(),
            call.to_owned(),
            body,
        )))
    }

    /// The answered body of one typed call; a link refusal is an error.
    pub async fn person_answer(
        &self,
        person: &signed::Person,
        call: &str,
        body: Value,
    ) -> Result<Value> {
        answered_body(call, &self.person_call(person, call, body).await?)
    }
}

/// One typed call on a fresh person link that must get no answer: the close
/// code Central ends the link with instead.
impl Fixture {
    pub async fn person_call_closed(
        &self,
        person: &signed::Person,
        call: &str,
        body: Value,
    ) -> Result<u16> {
        use futures_util::{SinkExt, StreamExt};
        use reqwest_websocket::Message;
        let bearer = signed::person_link::person_link_bearer(person, self.clock_time(), 100, 140)?;
        let public = PublicLink::start(&self.host).await?;
        let closed = async {
            let mut socket = signed::person_link::dial(
                &reqwest::Client::builder().no_proxy().build()?,
                &public.person_url(&person.organization),
                &bearer,
            )
            .await?;
            let frame = json!({"kind":"callCentral","correlationId":"019f0000-0000-7000-8000-00000000cfa1",
                "request":{"call":call,"envelope":{"target":person.organization,"body":body}}});
            socket.send(Message::Text(frame.to_string())).await?;
            match socket.next().await {
                Some(Ok(Message::Close { code, .. })) => Ok(u16::from(code)),
                other => Err(format!("{call} was answered instead of closed: {other:?}").into()),
            }
        }
        .await;
        public.close().await?;
        closed
    }
}

/// The answered body of a person-link call `result`.
pub(super) fn answered_body(call: &str, result: &Value) -> Result<Value> {
    result
        .pointer("/reply/envelope/body")
        .cloned()
        .ok_or_else(|| format!("{call} was not answered: {result}").into())
}

async fn person_call_on(
    host: Arc<TokioWorkspaceHost>,
    bearer: String,
    organization: String,
    call: String,
    body: Value,
) -> Result<Value> {
    use futures_util::{SinkExt, StreamExt};
    use reqwest_websocket::Message;
    let public = PublicLink::start(&host).await?;
    let result = async {
        let mut socket = signed::person_link::dial(
            &reqwest::Client::builder().no_proxy().build()?,
            &public.person_url(&organization),
            &bearer,
        )
        .await?;
        let correlation = "019f0000-0000-7000-8000-00000000cfa1";
        let frame = json!({"kind":"callCentral","correlationId":correlation,"request":{
            "call":call,"envelope":{"target":organization,"body":body}
        }});
        socket.send(Message::Text(frame.to_string())).await?;
        let Some(Ok(Message::Text(reply))) = socket.next().await else {
            return Err(format!("{call} was not answered").into());
        };
        let reply: Value = serde_json::from_str(&reply)?;
        if reply.get("correlationId") != Some(&json!(correlation)) {
            return Err(format!("uncorrelated {call} reply: {reply}").into());
        }
        reply
            .get("result")
            .cloned()
            .ok_or_else(|| format!("{call} reply without a result: {reply}").into())
    }
    .await;
    public.close().await?;
    result
}
