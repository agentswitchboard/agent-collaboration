use super::super::workerd_host::{RemoteRuntime, WorkerdHost};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::signin_fixtures::{
    self as fixture, NOW_SECONDS, Person, SignInKeys,
};
use fleet_identity_protocol::OrganizationId;
use router_clock::ManualClock;
use serde_json::{Value, json};
use std::sync::Arc;
pub const ORG: &str = "019f0000-0000-7000-8000-00000000d201";
pub const PROVISION: &str = "/internal/organization-provisioning";
pub const DIGEST: &str = "/internal/organization-statement-digest";
pub const REVISIONS: &str = "/internal/organization-authorization-revisions";
pub const DEVICE_LOGIN: &str = "/internal/device-login-decisions";
pub struct Fixture {
    pub host: WorkerdHost,
    pub keys: SignInKeys,
    pub clock: Arc<ManualClock>,
    pub org: OrganizationId,
    pub _plan_root: tempfile::TempDir,
    client: reqwest::Client,
}

#[derive(Clone, Copy)]
enum SignInStoreStart<'keks> {
    Fresh,
    /// Fresh, on a bridge that can evict the organization's object (the C2 witness bridge),
    /// with this KEK document bound as the Worker's `TICKET_KEY_WRAP_KEKS` secret.
    FreshEvictable {
        ticket_keks: &'keks str,
    },
    ColdPersistent {
        ticket_keks: &'keks str,
        directory: &'keks std::path::Path,
    },
    BeforeAllowanceAudit,
    BeforeWorkspaceMembers,
}

impl Fixture {
    pub async fn new() -> Self {
        Self::new_with_issuer(fixture::ISSUER).await
    }
    pub async fn new_with_issuer(issuer: &str) -> Self {
        Self::open_signin_store(issuer, SignInStoreStart::Fresh)
            .await
            .0
    }
    /// A fresh organization whose object a test can evict while its sockets stay open. The
    /// Worker's ticket KEK secret is bound, as a deployed Worker's is, so ticket custody
    /// outlives the eviction.
    pub async fn new_evictable(ticket_keks: &str) -> Self {
        Self::open_signin_store(
            fixture::ISSUER,
            SignInStoreStart::FreshEvictable { ticket_keks },
        )
        .await
        .0
    }
    /// Leave the first organization request to the test. The C2 bridge supplies
    /// the injected clock without an eager /test/clock request.
    pub(super) async fn cold_persistent(directory: &std::path::Path, ticket_keks: &str) -> Self {
        Self::open_signin_store(
            fixture::ISSUER,
            SignInStoreStart::ColdPersistent {
                directory,
                ticket_keks,
            },
        )
        .await
        .0
    }
    pub async fn new_before_allowance_audit() -> Self {
        Self::open_signin_store(fixture::ISSUER, SignInStoreStart::BeforeAllowanceAudit)
            .await
            .0
    }
    /// The organization's store as a 0001..=0027 Central left it, with its
    /// workspaces, reopened onto the current schema; also the 0027 ledger.
    pub async fn new_before_workspace_members() -> (Self, ReadOutcome) {
        let (fixture, ledger) =
            Self::open_signin_store(fixture::ISSUER, SignInStoreStart::BeforeWorkspaceMembers)
                .await;
        (fixture, ledger.unwrap())
    }
    async fn open_signin_store(
        issuer: &str,
        start: SignInStoreStart<'_>,
    ) -> (Self, Option<ReadOutcome>) {
        let keys = SignInKeys::start().await.unwrap();
        let root = tempfile::tempdir().unwrap();
        let plan = root.path().join("signin-plan.json");
        let mut bindings = json!({
            "CENTRAL_MACHINE_AUDIENCE":fixture::MACHINE_AUDIENCE,
            "CENTRAL_SIGN_IN_ISSUER":issuer,"CENTRAL_SIGN_IN_AUDIENCE":fixture::AUDIENCE,
            "CENTRAL_ADMIN_AUDIENCE":fixture::ADMIN_AUDIENCE,
            "CENTRAL_WEB_LINK_AUDIENCE":fixture::WEB_LINK_AUDIENCE,"CENTRAL_CLI_LINK_AUDIENCE":fixture::CLI_LINK_AUDIENCE,"CENTRAL_ALLOWED_WEB_ORIGIN":fixture::ALLOWED_WEB_ORIGIN,
            "CENTRAL_PUBLIC_ORIGIN":fixture::PUBLIC_ORIGIN,
            "CENTRAL_SIGN_IN_SERVICE_ID":"019f0000-0000-7000-8000-00000000d290"
        });
        if let (
            SignInStoreStart::FreshEvictable { ticket_keks }
            | SignInStoreStart::ColdPersistent { ticket_keks, .. },
            Some(bindings),
        ) = (start, bindings.as_object_mut())
        {
            bindings.insert("TICKET_KEY_WRAP_KEKS".to_owned(), json!(ticket_keks));
        }
        std::fs::write(
            &plan,
            serde_json::to_vec(&json!({"textBindings":bindings,"jwksFixtureUrl":keys.url}))
                .unwrap(),
        )
        .unwrap();
        let clock = Arc::new(
            ManualClock::starting_at(runtime_primitives::SyncTime::from_unix_millis(
                NOW_SECONDS * 1000,
            ))
            .unwrap(),
        );
        let host = match start {
            SignInStoreStart::ColdPersistent { directory, .. } => {
                WorkerdHost::open_persistent_c2(
                    clock.clone(),
                    &plan,
                    directory.canonicalize().unwrap(),
                )
                .await
            }
            SignInStoreStart::FreshEvictable { .. } => {
                WorkerdHost::open_c2(clock.clone(), &plan).await
            }
            SignInStoreStart::Fresh
            | SignInStoreStart::BeforeAllowanceAudit
            | SignInStoreStart::BeforeWorkspaceMembers => {
                WorkerdHost::open_signin(clock.clone(), &plan).await
            }
        }
        .unwrap();
        let org = ORG.to_owned().try_into().unwrap();
        let seed = match start {
            SignInStoreStart::Fresh
            | SignInStoreStart::FreshEvictable { .. }
            | SignInStoreStart::ColdPersistent { .. } => None,
            SignInStoreStart::BeforeAllowanceAudit => Some(("seedBeforeAllowanceAudit", 7)),
            SignInStoreStart::BeforeWorkspaceMembers => Some(("seedBeforeWorkspaceMembers", 27)),
        };
        let mut ledger = None;
        if let Some((command, versions)) = seed {
            let seeded = host
                .cold_runtime(&org)
                .control::<Result<Value, String>>("raw-engine-due-migration", &command)
                .await
                .unwrap()
                .unwrap();
            let seeded: ReadOutcome = serde_json::from_value(seeded["ledger"].clone()).unwrap();
            assert_eq!(seeded.rows.len(), versions);
            ledger = Some(seeded);
        }
        if !matches!(start, SignInStoreStart::ColdPersistent { .. }) {
            host.central(&org).await;
        }
        let fixture = Self {
            host,
            keys,
            clock,
            org,
            _plan_root: root,
            client: crate::workspace_requests::support::http_client_builder()
                .no_proxy()
                .build()
                .unwrap(),
        };
        (fixture, ledger)
    }
    pub async fn runtime(&self) -> Arc<RemoteRuntime> {
        self.host.central(&self.org).await
    }
    pub async fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        self.post_with(path, body, &[]).await
    }
    pub async fn post_with(
        &self,
        path: &str,
        body: &Value,
        headers: &[(&str, String)],
    ) -> (u16, Value) {
        let (status, bytes) = self.post_bytes(path, body, headers).await;
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, value)
    }
    pub async fn post_bytes(
        &self,
        path: &str,
        body: &Value,
        headers: &[(&str, String)],
    ) -> (u16, Vec<u8>) {
        self.request_bytes(reqwest::Method::POST, path, body, headers)
            .await
    }
    pub async fn request_bytes(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &Value,
        headers: &[(&str, String)],
    ) -> (u16, Vec<u8>) {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.host.signin_origin()))
            .header("content-type", "application/json")
            .body(serde_json::to_vec(body).unwrap());
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let response = request.send().await.unwrap();
        assert_eq!(
            response
                .headers()
                .get("x-collaboration-central-entry")
                .unwrap(),
            "collaboration-central-link-entry"
        );
        let status = response.status().as_u16();
        let bytes = response.bytes().await.unwrap().to_vec();
        (status, bytes)
    }
    pub async fn provision(&self) -> (u16, Value) {
        let stamp = fixture::stamp(ORG, NOW_SECONDS).unwrap();
        self.provision_statement(&stamp).await
    }

    /// Use the original signed bytes for digest, renewal and exact replay checks.
    pub async fn provision_statement(&self, stamp: &str) -> (u16, Value) {
        self.post(
            PROVISION,
            &json!({"organizationId":ORG,"organizationStatement":stamp}),
        )
        .await
    }
    pub async fn read(&self, sql: &'static str) -> ReadOutcome {
        self.runtime()
            .await
            .read(Statement { sql, args: vec![] })
            .await
            .unwrap()
    }
    pub async fn execute(&self, sql: &'static str, args: Vec<SqlValue>) {
        assert!(matches!(
            self.runtime()
                .await
                .run_batch(StatementBatch {
                    statements: vec![GuardedStatement {
                        statement: Statement { sql, args },
                        expect: RowExpectation::Exactly(1)
                    }],
                    alarm: AlarmUpdate::Unchanged
                })
                .await
                .unwrap(),
            BatchOutcome::Applied { .. }
        ));
    }
    pub async fn counts(&self) -> ReadOutcome {
        self.read("SELECT (SELECT COUNT(*) FROM signin_organization_identity),(SELECT COUNT(*) FROM signin_change_records),(SELECT COUNT(*) FROM admin_used_requests),(SELECT COUNT(*) FROM signin_authorization_floors),(SELECT COUNT(*) FROM signin_person_authorization_floors)").await
    }
    pub async fn floors(&self) {
        assert_eq!(
            self.post(REVISIONS, &org_revision(3, "active")).await.0,
            200
        );
        assert_eq!(
            self.post(REVISIONS, &person_revision(4, "active")).await.0,
            200
        );
    }
    /// A person's device approval, the stamped private decision a person authorizes.
    pub async fn device_approval(&self) -> (u16, Value) {
        self.post(
            DEVICE_LOGIN,
            &json!({"organizationId":ORG,"approver":fixture::OWNER,"permissionChecked":"machine:enroll",
                "requestId":"019f0000-0000-7000-8000-00000000d2a1","machineId":FIXTURE_MACHINE,
                "label":"Stamped probe","allowedWorkspaces":[],"approverSecondFactorAt":NOW_SECONDS-60,
                "codeExpiresAt":NOW_SECONDS+600}),
        )
        .await
    }
    pub async fn close(self) {
        self.host.close().await;
        self.keys.shutdown().await.unwrap();
    }
}
pub fn org_revision(revision: i64, state: &str) -> Value {
    json!({"kind":"organization","organizationId":ORG,"revision":revision,"state":state,"permissionPolicyDigest":fixture::POLICY})
}
pub fn person_revision(revision: i64, state: &str) -> Value {
    json!({"kind":"person","organizationId":ORG,"personId":fixture::OWNER,"subjectId":fixture::OWNER_SUBJECT,"revision":revision,"state":state})
}

/// Machine and enrollment IDs for the engine fixtures.
pub const FIXTURE_MACHINE: &str = "019f0000-0000-7000-8000-00000000b303";
pub const FIXTURE_ENROLLMENT: &str = "019f0000-0000-7000-8000-00000000b304";
impl Fixture {
    /// Seed an enrolled machine and the current approval in the owning store.
    pub async fn seed_machine(&self, label: &str) {
        self.execute("INSERT INTO login_machines(machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?,?,'enrolled',1,'2030-03-17T17:46:40Z','2030-03-17T17:46:40Z')",vec![super::super::support::text(FIXTURE_MACHINE),super::super::support::text(label)]).await;
        self.execute("INSERT INTO login_machine_approvals(approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,last_grant_at,created_at,updated_at) VALUES (?,?,?,?,'[]','enrolled',?,'machine:enroll',0,'2030-03-17T17:56:40Z',?,'2030-03-17T17:46:40Z','2030-03-17T17:46:40Z','2030-03-17T17:46:40Z')",vec![super::super::support::text(FIXTURE_ENROLLMENT),super::super::support::text(FIXTURE_ENROLLMENT),super::super::support::text(FIXTURE_MACHINE),super::super::support::text(label),super::super::support::text(fixture::OWNER),super::super::support::text(FIXTURE_ENROLLMENT)]).await;
    }

    /// Returns a fixture session caller whose token uses the seeded enrollment.
    pub async fn enrolled_session_caller(
        &self,
        label: &'static str,
        session: &str,
    ) -> super::super::support::FixtureCaller {
        self.seed_machine(label).await;
        let now = runtime_primitives::Clock::now(self.clock.as_ref()).unix_millis() / 1000;
        super::super::support::machine_caller(
            self.org.clone(),
            workspace_model::Caller::Session(workspace_ids::SessionRef {
                machine_id: FIXTURE_MACHINE.to_owned().try_into().unwrap(),
                session_id: session.to_owned().try_into().unwrap(),
            }),
            FIXTURE_ENROLLMENT.to_owned(),
            now,
        )
    }
}

/// Person-link calls by a signed person, with the token issued at the fixture clock.
impl Fixture {
    /// The fixture's injected clock, in seconds.
    pub fn clock_time(&self) -> i64 {
        runtime_primitives::Clock::now(self.clock.as_ref())
            .unix_millis()
            .div_euclid(1000)
    }

    fn person_url(&self, organization: &str) -> String {
        format!(
            "{}/v1/organizations/{organization}/ws/web",
            self.host.public_origin()
        )
    }

    /// The status of a `/ws/web` upgrade by `person`; 101 when admitted.
    pub async fn person_upgrade_status(
        &self,
        person: &Person,
    ) -> collaboration_central_conformance::ConformanceResult<u16> {
        let bearer = fixture::person_link::person_link_bearer(person, self.clock_time(), 100, 140)?;
        let response = fixture::person_link::upgrade_request(
            &self.client,
            &self.person_url(&person.organization),
            &bearer,
        )?
        .send()
        .await?;
        Ok(response.status().as_u16())
    }

    /// One typed call on a fresh person link; returns the call's `result`.
    pub async fn person_call(
        &self,
        person: &Person,
        call: &str,
        body: Value,
    ) -> collaboration_central_conformance::ConformanceResult<Value> {
        use futures_util::SinkExt;
        use reqwest_websocket::Message;
        let bearer = fixture::person_link::person_link_bearer(person, self.clock_time(), 100, 140)?;
        let mut socket = fixture::person_link::dial(
            &self.client,
            &self.person_url(&person.organization),
            &bearer,
        )
        .await?;
        let correlation = "019f0000-0000-7000-8000-00000000cfa1";
        let frame = json!({"kind":"callCentral","correlationId":correlation,"request":{
            "call":call,"envelope":{"target":person.organization,"body":body}
        }});
        socket.send(Message::Text(frame.to_string())).await?;
        let Message::Text(reply) = fixture::person_link::read(&mut socket, "person call").await?
        else {
            return Err(format!("{call} was not answered with text").into());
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

    /// One typed call on a fresh person link that must get no answer: the
    /// close code Central ends the link with instead.
    pub async fn person_call_closed(
        &self,
        person: &Person,
        call: &str,
        body: Value,
    ) -> collaboration_central_conformance::ConformanceResult<u16> {
        use futures_util::SinkExt;
        use reqwest_websocket::Message;
        let bearer = fixture::person_link::person_link_bearer(person, self.clock_time(), 100, 140)?;
        let mut socket = fixture::person_link::dial(
            &self.client,
            &self.person_url(&person.organization),
            &bearer,
        )
        .await?;
        let frame = json!({"kind":"callCentral","correlationId":"019f0000-0000-7000-8000-00000000cfa1",
            "request":{"call":call,"envelope":{"target":person.organization,"body":body}}});
        socket.send(Message::Text(frame.to_string())).await?;
        match fixture::person_link::read(&mut socket, "unanswered person call").await? {
            Message::Close { code, .. } => Ok(u16::from(code)),
            other => Err(format!("{call} was answered instead of closed: {other:?}").into()),
        }
    }

    /// The answered body of one typed call; a link refusal is an error.
    pub async fn person_answer(
        &self,
        person: &Person,
        call: &str,
        body: Value,
    ) -> collaboration_central_conformance::ConformanceResult<Value> {
        let result = self.person_call(person, call, body).await?;
        result
            .pointer("/reply/envelope/body")
            .cloned()
            .ok_or_else(|| format!("{call} was not answered: {result}").into())
    }
}
