//! A migrated SQLite Central store for this crate's unit tests.
//!
//! The composition steps run on a transaction the organization lends. These tests lend a real
//! SQLite transaction over the Central migrations, seeded with one enrolled machine, so a step
//! can be called directly with the facts its dispatch would have checked moments earlier.
use std::{
    convert::Infallible,
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering},
};

use central_engine_model::{Context, DueEntry, EngineTime};
use central_storage::{
    BatchOutcome, EngineAlarmTimes, ReadOutcome, SafeInteger, SqlValue, Statement, StatementBatch,
    StoreFailure,
};
use fleet_actor_identity::{
    SessionCallOutcome, SessionSecretSource, SessionService, SessionServiceError,
};
use fleet_approvals::{
    ApprovalActor, ApprovalCommitOwner, ApprovalCommitScope, ApprovalEnrollmentScope,
    ApprovalEnrollmentStanding, ApprovalStoreTransaction, complete_approval_commit,
};
use fleet_contracts::MachineConnectionAttachment;
use fleet_identity_protocol::{
    EndFleetSession, EndSessionTarget, HarnessKind, OrganizationId, RegisterFleetSession,
    RegisterFleetSessionReply, RegisterMode, RouterEndCause, SessionCreator, SessionKind,
    SessionSecret, UnixSeconds,
};
use fleet_lent_transaction::{CentralTransaction, OrganizationTransaction};
use fleet_machine_login::{
    MachineLoginService, link_authority::ValidatedMachineConnection, policy::DecisionTime,
};
use fleet_runtime_ports::{
    CentralStore, Clock, DueListQuery, IdSource, SyncTime, workspace_decode_error::corrupt,
};
use sqlx::{
    Column, Row, Sqlite, SqlitePool, ValueRef,
    query::Query,
    sqlite::{SqliteArguments, SqliteConnectOptions, SqlitePoolOptions},
};
use workspace_ids::{ActorIdentityId, CentralSessionId};

pub(crate) const ORGANIZATION: &str = "019ac19f-aa00-7000-8000-00000000a100";
const MACHINE: &str = "019ac19f-aa00-7000-8000-00000000a101";
const ENROLLMENT: &str = "019ac19f-aa00-7000-8000-00000000a102";
/// The seeded machine's attachment is valid until one day after the epoch.
pub(crate) const ATTACHMENT_EXPIRES_MS: i64 = 86_400_000;

const SEED: &str = "
INSERT INTO signin_organization_identity
VALUES ('019ac19f-aa00-7000-8000-00000000a100', 'fixture', 1, 1);
INSERT INTO login_machines (
    machine_id, label, state, enrollment_generation, created_at, updated_at
) VALUES (
    '019ac19f-aa00-7000-8000-00000000a101', 'Fixture machine', 'enrolled', 1,
    '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z'
);
INSERT INTO login_machine_approvals (
    approval_id, request_id, machine_id, label, allowed_workspaces, state,
    approved_by_person_id, permission_checked, base_generation, code_expires_at,
    machine_client_id, last_grant_at, created_at, updated_at
) VALUES (
    '019ac19f-aa00-7000-8000-00000000a102', '019ac19f-aa00-7000-8000-00000000a160',
    '019ac19f-aa00-7000-8000-00000000a101', 'Fixture machine', '[]', 'enrolled',
    '019ac19f-aa00-7000-8000-00000000a1e0', 'machine:enroll', 0, '1970-01-01T00:00:00.000Z',
    '019ac19f-aa00-7000-8000-00000000a102', '1970-01-01T00:00:00.000Z',
    '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z'
);";

static NEXT_STORE: AtomicU64 = AtomicU64::new(1);

pub(crate) fn organization() -> OrganizationId {
    OrganizationId::try_from(ORGANIZATION.to_owned()).unwrap()
}

pub(crate) struct CompositionStore {
    directory: Option<PathBuf>,
    pool: SqlitePool,
}

impl CompositionStore {
    pub(crate) async fn open() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "central-link-composition-{}-{}",
            std::process::id(),
            NEXT_STORE.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir(&directory).unwrap();
        let options = SqliteConnectOptions::new()
            .filename(directory.join("central.sqlite"))
            .create_if_missing(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        fleet_storage_schema::workspace_migrations::central_migrator()
            .run(&pool)
            .await
            .unwrap();
        sqlx::raw_sql(SEED).execute(&pool).await.unwrap();
        Self {
            directory: Some(directory),
            pool,
        }
    }

    /// Real migrated SQLite in memory (same schema, foreign keys, and transactions, without
    /// per-commit filesystem fsync) for high-iteration property and stress tests.
    pub(crate) async fn open_in_memory() -> Self {
        let options = SqliteConnectOptions::new()
            .in_memory(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        fleet_storage_schema::workspace_migrations::central_migrator()
            .run(&pool)
            .await
            .unwrap();
        sqlx::raw_sql(SEED).execute(&pool).await.unwrap();
        Self {
            directory: None,
            pool,
        }
    }

    /// The seeded machine's connection, restored against its enrollment rows at the epoch.
    pub(crate) async fn machine(&self) -> ValidatedMachineConnection {
        let attachment = MachineConnectionAttachment::from_token_claims(
            organization(),
            MACHINE.parse().unwrap(),
            ENROLLMENT.to_owned().try_into().unwrap(),
            ENROLLMENT.to_owned().try_into().unwrap(),
            UnixSeconds(ATTACHMENT_EXPIRES_MS / 1000),
        );
        let restored =
            MachineLoginService::for_organization(self, &organization(), &CountingIds::default())
                .restore_link(&attachment, DecisionTime { now_ms: 0 })
                .await
                .unwrap();
        let Ok(machine) = restored else {
            panic!("the seeded machine's attachment must restore");
        };
        machine
    }

    /// Lends the store's one connection as an applying transaction.
    pub(crate) async fn loan(&self) -> TestLoan {
        TestLoan {
            transaction: self.pool.begin().await.unwrap(),
            organization: organization(),
            alarm_marked: false,
        }
    }

    /// One count over the committed store.
    pub(crate) async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }

    /// A live delegate session of `parent`, registered and committed at `at_ms`.
    pub(crate) async fn register_delegate_session(
        &self,
        machine: &ValidatedMachineConnection,
        agent: &str,
        parent: &CentralSessionId,
        parent_secret: SessionSecret,
        number: u8,
        at_ms: i64,
    ) -> (CentralSessionId, SessionSecret) {
        let mut loan = self.loan().await;
        let request = RegisterFleetSession {
            agent_session_id: agent.parse().unwrap(),
            workspace_id: None,
            agent_program: HarnessKind::Codex,
            session_kind: SessionKind::Delegate {
                parent: parent.clone(),
            },
            creator: SessionCreator::Session {
                session_id: parent.clone(),
                presented: fleet_identity_protocol::PresentedSessionSecret::Secret {
                    secret: parent_secret,
                },
            },
            mode: RegisterMode::Initial {},
            title: None,
        };
        let ids = CountingIds(AtomicU64::new(0x9000 + 0x100 * u64::from(number)));
        let mut engine_ids = TestEngineIds(&ids);
        let mut context = Context {
            now: EngineTime::from_timestamp_millis(at_ms).unwrap(),
            ids: &mut engine_ids,
        };
        let registered = SessionService::in_transaction(&mut loan)
            .register(machine, request, &mut context, &mut SeededSecrets(number))
            .await
            .unwrap();
        loan.commit().await;
        let SessionCallOutcome::Answered(RegisterFleetSessionReply::Registered {
            central_session_id,
            secret,
            ..
        }) = registered
        else {
            panic!("the delegate session must register, got {registered:?}");
        };
        (central_session_id, secret)
    }

    /// A live ordinary session of the seeded machine, `agent`, registered and committed at
    /// `at_ms` as a register call would, in a workspace the machine may use: its central id
    /// and the secret it was issued. Each fixture `number` draws its own ids and secret.
    pub(crate) async fn register_session(
        &self,
        machine: &ValidatedMachineConnection,
        agent: &str,
        number: u8,
        at_ms: i64,
    ) -> (CentralSessionId, SessionSecret) {
        sqlx::raw_sql(WORKSPACE_SEED)
            .execute(&self.pool)
            .await
            .unwrap();
        self.seed_owner_member().await;
        let mut loan = self.loan().await;
        let request = RegisterFleetSession {
            agent_session_id: agent.parse().unwrap(),
            workspace_id: Some(WORKSPACE.parse().unwrap()),
            agent_program: HarnessKind::Codex,
            session_kind: SessionKind::Ordinary {},
            creator: SessionCreator::RouterOperator {},
            mode: RegisterMode::Initial {},
            title: None,
        };
        let ids = CountingIds(AtomicU64::new(0x9000 + 0x100 * u64::from(number)));
        let mut engine_ids = TestEngineIds(&ids);
        let mut context = Context {
            now: EngineTime::from_timestamp_millis(at_ms).unwrap(),
            ids: &mut engine_ids,
        };
        let registered = SessionService::in_transaction(&mut loan)
            .register(machine, request, &mut context, &mut SeededSecrets(number))
            .await
            .unwrap();
        loan.commit().await;
        let SessionCallOutcome::Answered(RegisterFleetSessionReply::Registered {
            central_session_id,
            address,
            secret,
        }) = registered
        else {
            panic!("the fixture session must register, got {registered:?}");
        };
        assert_eq!(&address.machine_id, machine.machine_id());
        assert_eq!(address.session_id.as_str(), agent);
        (central_session_id, secret)
    }

    /// Ends the session as its Router gives it up, and commits.
    pub(crate) async fn end_session(
        &self,
        machine: &ValidatedMachineConnection,
        session: &CentralSessionId,
        at_ms: i64,
    ) {
        let mut loan = self.loan().await;
        let ids = CountingIds::default();
        let mut engine_ids = TestEngineIds(&ids);
        let mut context = Context {
            now: EngineTime::from_timestamp_millis(at_ms).unwrap(),
            ids: &mut engine_ids,
        };
        let request = EndFleetSession {
            target: EndSessionTarget::CentralId {
                session_id: session.clone(),
                attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
            },
            cause: RouterEndCause::GivenUp {},
        };
        SessionService::in_transaction(&mut loan)
            .end(machine, request, &mut context)
            .await
            .unwrap();
        loan.commit().await;
    }
}

/// The Owner who asks Central to create sessions: live floors and an active
/// manager membership in the fixture workspace (`workspace-collaboration/DEL-04`).
pub(crate) const OWNER: &str = "019ac19f-aa00-7000-8000-00000000a1e0";
const OWNER_STANDING_SEED: &str = "
INSERT OR IGNORE INTO signin_authorization_floors
VALUES ('019ac19f-aa00-7000-8000-00000000a100', 3, 'active', 'fixture-policy', 0, 0, 0);
INSERT OR IGNORE INTO signin_person_authorization_floors
VALUES ('019ac19f-aa00-7000-8000-00000000a1e1', '019ac19f-aa00-7000-8000-00000000a100',
    '019ac19f-aa00-7000-8000-00000000a1e0', 4, 'active', 0, 0);
INSERT OR IGNORE INTO workspace_members (
    membership_id, workspace_id, person_id, role, state, membership_generation, added_via,
    added_by_person_id, removed_at, removed_by_person_id, created_at, updated_at
) VALUES (
    '019ac19f-aa00-7000-8000-00000000a1e2', '019ac19f-aa00-7000-8000-00000000a1f0',
    '019ac19f-aa00-7000-8000-00000000a1e0', 'workspace_manager', 'active', 1,
    'owner_self_join', '019ac19f-aa00-7000-8000-00000000a1e0', NULL, NULL,
    '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z'
);";

impl CompositionStore {
    /// Seeds the Owner's floors and membership; the fixture workspace must exist.
    pub(crate) async fn seed_owner_member(&self) {
        sqlx::raw_sql(OWNER_STANDING_SEED)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// Runs one fixture statement on the committed store.
    pub(crate) async fn execute(&self, sql: &'static str) {
        sqlx::raw_sql(sql).execute(&self.pool).await.unwrap();
    }
}

/// The workspace fixture sessions live in, allowed to the seeded machine.
const WORKSPACE: &str = "019ac19f-aa00-7000-8000-00000000a1f0";
const WORKSPACE_SEED: &str = "
INSERT OR IGNORE INTO directory_workspaces (workspace_id, name, state, created_at, updated_at)
VALUES ('019ac19f-aa00-7000-8000-00000000a1f0', 'Fixture workspace', 'active',
    '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z');
INSERT OR IGNORE INTO login_machine_allowances (
    allowance_id, machine_id, workspace_id, state, change_request_id, change_origin,
    created_at, updated_at
) VALUES (
    '019ac19f-aa00-7000-8000-00000000a1f1', '019ac19f-aa00-7000-8000-00000000a101',
    '019ac19f-aa00-7000-8000-00000000a1f0', 'active', 'fixture', 'person',
    '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z'
);";

/// A distinct secret for each fixture session.
struct SeededSecrets(u8);

impl SessionSecretSource for SeededSecrets {
    fn new_session_secret(&mut self) -> Result<SessionSecret, SessionServiceError> {
        Ok(SessionSecret::from_bytes(&[self.0; 32]))
    }
}

/// The injected id source, as the machines draw from it.
pub(crate) struct TestEngineIds<'source>(pub(crate) &'source dyn IdSource);

impl central_engine_model::IdSource for TestEngineIds<'_> {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0.new_id()
    }
}

impl TestLoan {
    pub(crate) async fn commit(self) {
        self.transaction.commit().await.unwrap();
    }

    /// Whether an apply asked this loan's commit to publish the Engine alarm.
    pub(crate) fn alarm_marked(&self) -> bool {
        self.alarm_marked
    }
}

impl crate::EngineAlarmMarking for TestLoan {
    fn mark_engine_alarm_dirty(&mut self) {
        self.alarm_marked = true;
    }
}

impl Drop for CompositionStore {
    fn drop(&mut self) {
        if let Some(directory) = &self.directory {
            let _ = std::fs::remove_dir_all(directory);
        }
    }
}

impl CentralStore for CompositionStore {
    async fn run_batch(&self, _: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        panic!("restoring a machine attachment never writes")
    }

    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        let mut connection = self.pool.acquire().await.map_err(sql_failure)?;
        read_statement(&mut connection, statement).await
    }

    async fn read_timed_due_entries(&self, _: DueListQuery) -> Result<Vec<DueEntry>, StoreFailure> {
        panic!("restoring a machine attachment never reads due work")
    }

    async fn engine_alarm_inputs(&self) -> Result<EngineAlarmTimes, StoreFailure> {
        panic!("restoring a machine attachment never reads alarm inputs")
    }

    async fn published_alarm(&self) -> Result<Option<EngineTime>, StoreFailure> {
        panic!("restoring a machine attachment never reads the published alarm")
    }
}

/// The organization's applying transaction on the test store.
pub(crate) struct TestLoan {
    alarm_marked: bool,
    transaction: sqlx::Transaction<'static, Sqlite>,
    organization: OrganizationId,
}

impl CentralTransaction for TestLoan {
    type Database = Sqlite;

    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        &mut *self.transaction
    }

    fn rows_affected(result: sqlx::sqlite::SqliteQueryResult) -> u64 {
        result.rows_affected()
    }
}

impl OrganizationTransaction for TestLoan {
    fn organization_id(&self) -> &OrganizationId {
        &self.organization
    }
}

impl ApprovalStoreTransaction for TestLoan {
    async fn read_approval_statement(
        &mut self,
        statement: Statement,
    ) -> Result<ReadOutcome, StoreFailure> {
        read_statement(&mut self.transaction, statement).await
    }

    async fn execute_approval_statement(
        &mut self,
        statement: Statement,
    ) -> Result<u64, StoreFailure> {
        Ok(bind_statement(statement)
            .execute(&mut *self.transaction)
            .await
            .map_err(sql_failure)?
            .rows_affected())
    }

    async fn approval_enrollment_standing(
        &mut self,
        _scope: &ApprovalEnrollmentScope,
    ) -> Result<ApprovalEnrollmentStanding, StoreFailure> {
        Ok(ApprovalEnrollmentStanding::Live)
    }

    async fn approval_decision_caller(
        &mut self,
        _organization: &OrganizationId,
        actor: &ApprovalActor,
    ) -> Result<ActorIdentityId, StoreFailure> {
        let id = match actor {
            ApprovalActor::Person(person) => person.as_str(),
            ApprovalActor::Session(session) => session.session_id.as_str(),
        };
        id.parse()
            .map_err(|_| fleet_runtime_ports::workspace_decode_error::corrupt("test_actor"))
    }
}

pub(crate) struct FixedClock(pub i64);

impl Clock for FixedClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0)
    }
}

/// UUIDv7-shaped ids in a fixed sequence.
#[derive(Default)]
pub(crate) struct CountingIds(AtomicU64);

impl IdSource for CountingIds {
    fn new_id(&self) -> uuid::Uuid {
        let number = self.0.fetch_add(1, Ordering::Relaxed);
        uuid::Uuid::from_u128(0x019a_c19f_aa00_7000_8000_0000_0010_0000 + u128::from(number))
    }
}

type Applying<'a, Output> = Pin<Box<dyn Future<Output = Output> + 'a>>;

struct InlineCommit<'a, Output>(Box<dyn FnOnce(ApprovalCommitScope) -> Applying<'a, Output> + 'a>);

impl<'a, Output: 'a> ApprovalCommitOwner<Output> for InlineCommit<'a, Output> {
    type Error = Infallible;
    type Commit = Applying<'a, Result<Output, Infallible>>;

    fn apply_and_commit(self, scope: ApprovalCommitScope) -> Self::Commit {
        let applying = (self.0)(scope);
        Box::pin(async move { Ok(applying.await) })
    }
}

/// Runs `apply` with the commit scope a host would lend for one applying transaction.
pub(crate) async fn within_commit<'a, Output: 'a>(
    apply: impl FnOnce(ApprovalCommitScope) -> Applying<'a, Output> + 'a,
) -> Output {
    match complete_approval_commit(InlineCommit(Box::new(apply))).await {
        Ok((_, output)) => output,
        Err(never) => match never {},
    }
}

fn sql_failure(error: sqlx::Error) -> StoreFailure {
    eprintln!("composition test statement rejected: {error}");
    StoreFailure::Unavailable
}

async fn read_statement(
    connection: &mut sqlx::SqliteConnection,
    statement: Statement,
) -> Result<ReadOutcome, StoreFailure> {
    let rows = bind_statement(statement)
        .fetch_all(connection)
        .await
        .map_err(sql_failure)?;
    let columns = rows.first().map_or_else(Vec::new, |row| {
        row.columns()
            .iter()
            .map(|column| column.name().to_owned())
            .collect()
    });
    let rows = rows
        .iter()
        .map(|row| {
            row.columns()
                .iter()
                .map(|column| {
                    let name = column.name();
                    let raw = row.try_get_raw(name).map_err(|_| corrupt(name))?;
                    if raw.is_null() {
                        Ok(SqlValue::Null)
                    } else if let Ok(number) = row.try_get::<i64, _>(name) {
                        SafeInteger::new(number)
                            .map(SqlValue::Integer)
                            .map_err(|_| corrupt(name))
                    } else {
                        row.try_get::<String, _>(name)
                            .map(SqlValue::Text)
                            .map_err(|_| corrupt(name))
                    }
                })
                .collect()
        })
        .collect::<Result<Vec<Vec<_>>, _>>()?;
    Ok(ReadOutcome { columns, rows })
}

fn bind_statement(statement: Statement) -> Query<'static, Sqlite, SqliteArguments> {
    let mut query = sqlx::query(statement.sql);
    for value in statement.args {
        query = match value {
            SqlValue::Null => query.bind(None::<String>),
            SqlValue::Text(value) => query.bind(value),
            SqlValue::Integer(value) => query.bind(value.get()),
            SqlValue::Blob(value) => query.bind(value),
        };
    }
    query
}
