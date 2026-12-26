pub use super::session_requests::{answered_register, delegate, presented, register, registered};
use super::statement_observer::{ObservedRead, ObservedReads, StatementObserver};

#[path = "fixture_transaction_calls.rs"]
mod transaction_calls;
use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use central_engine_model::{Context, EngineTime, IdSource};
use fleet_actor_identity::{
    AuthenticatedSession, ListSessionsPage, ListSessionsRequest, RegisteredSessionRecord,
    RevokeSessionReply, RevokeSessionTarget, SessionCallOutcome, SessionListError,
    SessionLookupScope, SessionSecretSource, SessionService, SessionServiceError,
};
use fleet_contracts::{ClientId, MachineConnectionAttachment};
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndedSessionsPage, EndedSessionsSince, EnrollmentId,
    OrganizationId, PresentedSessionSecret, RegisterFleetSession, RegisterFleetSessionReply,
    SessionSecret, UnixSeconds, UpdateSessionTitle, UpdateSessionTitleReply,
};
use fleet_lent_transaction::{CentralTransaction, OrganizationTransaction};
use fleet_machine_login::link_authority::{ValidatedMachineConnection, restore_fixture_link};
use fleet_store_sqlx::SqliteObjectStore;
use sqlx::{Connection, Sqlite, SqliteConnection, sqlite::SqliteConnectOptions};
use workspace_ids::{CentralSessionId, MachineId, SessionRef, WorkspaceId};

pub const FIXED_TIME: &str = "2026-11-22T10:00:00.000Z";
/// The workspace every fixture machine may use from the start.
pub const WORKSPACE: u16 = 800;

pub fn id(number: u16) -> String {
    format!("019ac1c0-0000-7000-8000-00000000{number:04x}")
}

pub fn workspace(number: u16) -> WorkspaceId {
    id(number).parse().unwrap()
}

pub struct HeldIds(u16);
impl IdSource for HeldIds {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0 += 1;
        id(self.0).parse().unwrap()
    }
}

struct HeldSecrets {
    seed: u8,
    available: bool,
}
impl SessionSecretSource for HeldSecrets {
    fn new_session_secret(&mut self) -> Result<SessionSecret, SessionServiceError> {
        if !self.available {
            return Err(SessionServiceError::SecretUnavailable);
        }
        self.seed += 1;
        Ok(secret(self.seed))
    }
}

pub fn secret(seed: u8) -> SessionSecret {
    SessionSecret::from_bytes(&[seed; 32])
}

pub fn time(offset_millis: i64) -> EngineTime {
    let base = FIXED_TIME.parse::<EngineTime>().unwrap().timestamp_millis();
    EngineTime::from_timestamp_millis(base + offset_millis).unwrap()
}

struct SqliteTransaction<'a> {
    connection: &'a mut SqliteConnection,
    organization: &'a OrganizationId,
    reads: std::sync::Arc<ObservedReads>,
}

impl OrganizationTransaction for SqliteTransaction<'_> {
    fn organization_id(&self) -> &OrganizationId {
        self.organization
    }
}
impl CentralTransaction for SqliteTransaction<'_> {
    type Database = Sqlite;
    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        StatementObserver {
            connection: self.connection,
            reads: self.reads.clone(),
        }
    }
    fn rows_affected(result: <Sqlite as sqlx::Database>::QueryResult) -> u64 {
        result.rows_affected()
    }
}

pub enum Operation {
    Close(fleet_identity_protocol::CloseFleetSession),
    Reopen(fleet_identity_protocol::ReopenFleetSession),
    Closed(fleet_identity_protocol::ClosedMachineSessions),
    Register(RegisterFleetSession),
    End(EndFleetSession),
    EndedSince(EndedSessionsSince),
    UpdateTitle(UpdateSessionTitle),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Receipt {
    Close(SessionCallOutcome<fleet_identity_protocol::CloseFleetSessionReply>),
    Reopen(SessionCallOutcome<fleet_identity_protocol::ReopenFleetSessionReply>),
    Closed(SessionCallOutcome<fleet_identity_protocol::ClosedMachineSessionsPage>),
    Register(SessionCallOutcome<RegisterFleetSessionReply>),
    End(SessionCallOutcome<EndFleetSessionReply>),
    EndedSince(SessionCallOutcome<EndedSessionsPage>),
    UpdateTitle(SessionCallOutcome<UpdateSessionTitleReply>),
}

pub struct SessionStoreFixture {
    _root: tempfile::TempDir,
    path: PathBuf,
    organization: OrganizationId,
    pub caller: SessionLookupScope,
    ids: HeldIds,
    secrets: HeldSecrets,
    reads: std::sync::Arc<ObservedReads>,
    /// The next id for a row the fixture seeds directly.
    seeded_rows: std::sync::atomic::AtomicU16,
    /// The encoded size an ended-since page may take.
    page_budget: usize,
}

impl SessionStoreFixture {
    pub async fn new() -> Self {
        Self::for_organization(id(700).try_into().unwrap()).await
    }

    pub async fn for_organization(organization: OrganizationId) -> Self {
        Self::with_schema(
            organization,
            fleet_storage_schema::workspace_migrations::central_migrator(),
        )
        .await
    }

    pub async fn with_schema(
        organization: OrganizationId,
        schema: sqlx::migrate::Migrator,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root
            .path()
            .join(format!("{}.sqlite", organization.as_str()));
        let mut connection = Self::open_path(&path).await;
        schema.run(&mut connection).await.unwrap();
        let caller = SessionLookupScope {
            machine_id: id(1).parse().unwrap(),
            enrollment_id: EnrollmentId::try_from(id(2)).unwrap(),
        };
        connection.close().await.unwrap();
        let fixture = Self {
            _root: root,
            path,
            organization,
            caller,
            ids: HeldIds(100),
            reads: std::sync::Arc::default(),
            secrets: HeldSecrets {
                seed: 0,
                available: true,
            },
            seeded_rows: std::sync::atomic::AtomicU16::new(3_000),
            page_budget: usize::MAX,
        };
        let machine = fixture.caller.machine_id.clone();
        let enrollment = fixture.caller.enrollment_id.clone();
        fixture.add_machine(&machine, &enrollment, 3).await;
        fixture
            .execute(
                "INSERT INTO signin_authorization_floors VALUES (?,3,'active','policy',0,0,0)",
                &[fixture.organization_id().as_str()],
            )
            .await;
        fixture
            .execute(
                "INSERT INTO signin_person_authorization_floors VALUES (?,?,?,4,'active',0,0)",
                &[&id(93), fixture.organization_id().as_str(), &id(4)],
            )
            .await;
        fixture.add_workspace(WORKSPACE, "active").await;
        fixture.allow(&machine, WORKSPACE).await;
        fixture
    }

    async fn open_path(path: &Path) -> SqliteConnection {
        SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap()
    }

    pub fn refuse_future_secrets(&mut self) {
        self.secrets.available = false;
    }

    /// Later ended-since pages fit `bytes` of encoded JSON.
    pub fn limit_page_bytes(&mut self, bytes: usize) {
        self.page_budget = bytes;
    }

    pub fn dispatched_reads(&self) -> Vec<ObservedRead> {
        std::mem::take(&mut *self.reads.lock().unwrap())
    }

    pub fn database_path(&self) -> &Path {
        &self.path
    }

    pub async fn open(&self) -> SqliteConnection {
        Self::open_path(&self.path).await
    }

    pub async fn execute(&self, sql: &'static str, binds: &[&str]) {
        let mut connection = self.open().await;
        let mut query = sqlx::query(sql);
        for bind in binds {
            query = query.bind(*bind);
        }
        query.execute(&mut connection).await.unwrap();
        connection.close().await.unwrap();
    }

    pub async fn add_workspace(&self, number: u16, state: &str) {
        self.execute(
            "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?,?,?,?,?)",
            &[&id(number), &format!("Workspace {number}"), state, FIXED_TIME, FIXED_TIME],
        )
        .await;
        self.execute("INSERT INTO workspace_members (membership_id, workspace_id, person_id, role, state, membership_generation, added_via, added_by_person_id, created_at, updated_at) VALUES (?,?,?,'workspace_manager','active',1,'owner_self_join',?,?,?)",
            &[&id(self.seeded_rows.fetch_add(1,std::sync::atomic::Ordering::Relaxed)), &id(number), &id(4), &id(4), FIXED_TIME, FIXED_TIME]).await;
    }

    /// The machine may use the workspace now.
    pub async fn allow(&self, machine: &MachineId, number: u16) {
        let allowance = id(self
            .seeded_rows
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        self.execute(
            "INSERT INTO login_machine_allowances (allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) VALUES (?,?,?,'active','fixture','person',?,?) ON CONFLICT (machine_id,workspace_id) DO UPDATE SET state='active'",
            &[&allowance, machine.as_str(), &id(number), FIXED_TIME, FIXED_TIME],
        )
        .await;
    }

    /// A person took the workspace away from the machine (D85).
    pub async fn withdraw(&self, machine: &MachineId, number: u16) {
        self.execute(
            "UPDATE login_machine_allowances SET state='withdrawn' WHERE machine_id=? AND workspace_id=?",
            &[machine.as_str(), &id(number)],
        )
        .await;
    }

    /// The two workspaces work together, or no longer do (D97).
    pub async fn collaborate(&self, one: u16, other: u16, state: &str) {
        let (lower, higher) = (id(one.min(other)), id(one.max(other)));
        self.execute(
            "INSERT INTO workspace_collaborations (collaboration_id,workspace_a_id,workspace_b_id,state,created_at,updated_at) VALUES (?,?,?,?,?,?) ON CONFLICT (workspace_a_id,workspace_b_id) DO UPDATE SET state=excluded.state",
            &[&id(one + other + 2_000), &lower, &higher, state, FIXED_TIME, FIXED_TIME],
        )
        .await;
    }

    pub async fn apply(
        &mut self,
        operation: Operation,
        at: i64,
    ) -> Result<Receipt, SessionServiceError> {
        self.apply_with_connection(operation, at, None).await
    }

    pub async fn capture_connection(&self, at: i64) -> ValidatedMachineConnection {
        let attachment = self.attachment(at);
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lender = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let authority = restore_fixture_link(
                    &mut lender,
                    &attachment,
                    &self.organization,
                    time(at).timestamp_millis(),
                )
                .await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue(
                    authority,
                ))
            })
            .await;
        store.close().await;
        match result.unwrap() {
            ControlFlow::Continue(Ok(authority)) => authority,
            ControlFlow::Continue(Err(_)) => panic!("fixture link admission was refused"),
            ControlFlow::Break(never) => match never {},
        }
    }

    fn attachment(&self, at: i64) -> MachineConnectionAttachment {
        MachineConnectionAttachment::from_token_claims(
            self.organization.clone(),
            self.caller.machine_id.clone(),
            self.caller.enrollment_id.clone(),
            ClientId::try_from(self.caller.enrollment_id.as_str().to_owned()).unwrap(),
            UnixSeconds(time(at).timestamp() + 60),
        )
    }

    pub async fn apply_with_connection(
        &mut self,
        operation: Operation,
        at: i64,
        admitted: Option<&ValidatedMachineConnection>,
    ) -> Result<Receipt, SessionServiceError> {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let admitted = match admitted {
                    Some(connection) => Ok(connection.clone()),
                    None => {
                        restore_fixture_link(
                            &mut lent,
                            &self.attachment(at),
                            &self.organization,
                            time(at).timestamp_millis(),
                        )
                        .await?
                    }
                };
                let Ok(admitted) = admitted else {
                    return Ok(ControlFlow::Continue(match operation {
                        Operation::Close(_) => Receipt::Close(SessionCallOutcome::Revoked),
                        Operation::Reopen(_) => Receipt::Reopen(SessionCallOutcome::Revoked),
                        Operation::Closed(_) => Receipt::Closed(SessionCallOutcome::Revoked),
                        Operation::Register(_) => Receipt::Register(SessionCallOutcome::Revoked),
                        Operation::End(_) => Receipt::End(SessionCallOutcome::Revoked),
                        Operation::EndedSince(_) => {
                            Receipt::EndedSince(SessionCallOutcome::Revoked)
                        }
                        Operation::UpdateTitle(_) => {
                            Receipt::UpdateTitle(SessionCallOutcome::Revoked)
                        }
                    }));
                };
                let mut service = SessionService::in_transaction(&mut lent);
                let mut context = Context {
                    now: time(at),
                    ids: &mut self.ids,
                };
                let result = match operation {
                    Operation::Close(request) => service
                        .close_session(&admitted, request, &mut context)
                        .await
                        .map(Receipt::Close),
                    Operation::Reopen(request) => service
                        .reopen_session(&admitted, request, &mut context)
                        .await
                        .map(Receipt::Reopen),
                    Operation::Closed(request) => service
                        .list_closed_machine_sessions(&admitted, request, self.page_budget)
                        .await
                        .map(Receipt::Closed),
                    Operation::Register(request) => service
                        .register(&admitted, request, &mut context, &mut self.secrets)
                        .await
                        .map(Receipt::Register),
                    Operation::End(request) => service
                        .end(&admitted, request, &mut context)
                        .await
                        .map(Receipt::End),
                    Operation::EndedSince(request) => service
                        .ended_sessions_since(&admitted, request, self.page_budget)
                        .await
                        .map(|outcome| {
                            Receipt::EndedSince(match outcome {
                                SessionCallOutcome::Answered((page, _)) => {
                                    SessionCallOutcome::Answered(page)
                                }
                                SessionCallOutcome::Revoked => SessionCallOutcome::Revoked,
                            })
                        }),
                    Operation::UpdateTitle(request) => service
                        .update_title(&admitted, request, time(at))
                        .await
                        .map(Receipt::UpdateTitle),
                };
                Ok(match result {
                    Ok(receipt) => ControlFlow::Continue(receipt),
                    Err(failure) => ControlFlow::Break(failure),
                })
            })
            .await;
        store.close().await;
        match result? {
            ControlFlow::Continue(receipt) => Ok(receipt),
            ControlFlow::Break(failure) => Err(failure),
        }
    }

    /// One authenticated call in its own transaction, which commits the first
    /// confirmation of the secret.
    pub async fn authenticate(
        &mut self,
        connection: &ValidatedMachineConnection,
        session_id: &CentralSessionId,
        presented: &PresentedSessionSecret,
        at: i64,
    ) -> Option<AuthenticatedSession> {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |executor| {
                let mut lent = SqliteTransaction {
                    connection: executor,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let mut context = Context {
                    now: time(at),
                    ids: &mut self.ids,
                };
                let admitted = SessionService::in_transaction(&mut lent)
                    .authenticate_live_session(connection, session_id, presented, &mut context)
                    .await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue(
                    admitted,
                ))
            })
            .await;
        store.close().await;
        let ControlFlow::Continue(admitted) = result.unwrap();
        admitted
    }

    async fn open_tokio_store(&self) -> SqliteObjectStore {
        SqliteObjectStore::open_and_migrate(
            &self.path,
            &fleet_storage_schema::workspace_migrations::central_migrator(),
        )
        .await
        .unwrap()
    }

    pub async fn count(&self, sql: &'static str) -> i64 {
        let mut connection = self.open().await;
        let count = sqlx::query_scalar(sql)
            .fetch_one(&mut connection)
            .await
            .unwrap();
        connection.close().await.unwrap();
        count
    }

    pub async fn text(&self, sql: &'static str) -> String {
        let mut connection = self.open().await;
        let value = sqlx::query_scalar(sql)
            .fetch_one(&mut connection)
            .await
            .unwrap();
        connection.close().await.unwrap();
        value
    }

    pub fn organization_id(&self) -> &OrganizationId {
        &self.organization
    }

    pub async fn add_machine(
        &self,
        machine_id: &MachineId,
        enrollment_id: &EnrollmentId,
        request_seed: u16,
    ) {
        let mut connection = self.open().await;
        sqlx::query("INSERT INTO login_machines (machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?,'Fixture machine','enrolled',1,?,?)")
            .bind(machine_id.as_str()).bind(FIXED_TIME).bind(FIXED_TIME)
            .execute(&mut connection).await.unwrap();
        sqlx::query("INSERT INTO login_machine_approvals (approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,last_grant_at,created_at,updated_at) VALUES (?,?,?,'Fixture machine','[]','enrolled',?,'machine:enroll',0,?,?,?,?,?)")
            .bind(enrollment_id.as_str()).bind(id(request_seed)).bind(machine_id.as_str())
            .bind(id(4)).bind(FIXED_TIME).bind(enrollment_id.as_str()).bind(FIXED_TIME)
            .bind(FIXED_TIME).bind(FIXED_TIME).execute(&mut connection).await.unwrap();
        connection.close().await.unwrap();
    }

    pub async fn revoke(
        &mut self,
        organization_id: &OrganizationId,
        target: RevokeSessionTarget,
        at: i64,
    ) -> Result<SessionCallOutcome<RevokeSessionReply>, SessionServiceError> {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let mut context = Context {
                    now: time(at),
                    ids: &mut self.ids,
                };
                let outcome = SessionService::in_transaction(&mut lent)
                    .revoke(organization_id, target, &mut context)
                    .await;
                Ok(match outcome {
                    Ok(reply) => ControlFlow::Continue(reply),
                    Err(failure) => ControlFlow::Break(failure),
                })
            })
            .await;
        store.close().await;
        match result? {
            ControlFlow::Continue(reply) => Ok(reply),
            ControlFlow::Break(failure) => Err(failure),
        }
    }

    pub async fn lookup_by_id(
        &self,
        organization_id: &OrganizationId,
        session_id: &CentralSessionId,
    ) -> Result<Option<RegisteredSessionRecord>, central_storage::StoreFailure> {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let record = SessionService::in_transaction(&mut lent)
                    .lookup_registered_session_by_id(organization_id, session_id)
                    .await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue(record))
            })
            .await;
        store.close().await;
        let ControlFlow::Continue(record) = result?;
        Ok(record)
    }

    pub async fn lookup_by_address(
        &self,
        organization_id: &OrganizationId,
        address: &SessionRef,
    ) -> Result<Option<RegisteredSessionRecord>, central_storage::StoreFailure> {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let record = SessionService::in_transaction(&mut lent)
                    .lookup_registered_session_by_address(organization_id, address)
                    .await?;
                Ok(ControlFlow::<std::convert::Infallible, _>::Continue(record))
            })
            .await;
        store.close().await;
        let ControlFlow::Continue(record) = result?;
        Ok(record)
    }

    pub async fn list_sessions(
        &self,
        organization_id: &OrganizationId,
        request: ListSessionsRequest,
        at: i64,
    ) -> Result<ListSessionsPage, SessionListError> {
        let store = self.open_tokio_store().await;
        let result = store
            .run_transaction(async |connection| {
                let mut lent = SqliteTransaction {
                    connection,
                    organization: &self.organization,
                    reads: self.reads.clone(),
                };
                let page = SessionService::in_transaction(&mut lent)
                    .list_sessions(organization_id, request, time(at))
                    .await;
                Ok(match page {
                    Ok(page) => ControlFlow::Continue(page),
                    Err(error) => ControlFlow::Break(error),
                })
            })
            .await;
        store.close().await;
        match result? {
            ControlFlow::Continue(page) => Ok(page),
            ControlFlow::Break(error) => Err(error),
        }
    }
}
