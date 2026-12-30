use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
};

use central_engine_model::IdSource;
use central_storage::{ReadOutcome, SafeInteger, SqlValue, Statement, StoreFailure};
use fleet_approvals::{
    ApprovalActor, ApprovalApplyFailure, ApprovalApplyingStore, ApprovalCommitOwner,
    ApprovalCommitProof, ApprovalCommitScope, ApprovalEnrollmentScope, ApprovalEnrollmentStanding,
    ApprovalHolderAdmission, ApprovalHolderScope, ApprovalSession, ApprovalStoreTransaction,
    PendingApprovalEffects, PendingApprovalReply, complete_approval_commit,
};
use fleet_identity_protocol::OrganizationId;
use fleet_lent_transaction::{CentralTransaction, OrganizationTransaction};
use fleet_runtime_ports::{Clock, SyncTime, workspace_decode_error::corrupt};
use sqlx::{
    Column, Row, Sqlite, SqlitePool, Transaction, ValueRef,
    query::Query,
    sqlite::{SqliteArguments, SqliteConnectOptions, SqlitePoolOptions},
};
use workspace_ids::ActorIdentityId;

#[path = "native_approval_store_commit.rs"]
mod native_approval_store_commit;
use native_approval_store_commit::NativeApprovalCommit;
#[path = "native_approval_crash_cut.rs"]
mod crash_cut;
pub use crash_cut::{CrashCut, CrashCutAttachment};
#[path = "native_approval_due_evidence.rs"]
mod due_evidence;
#[path = "native_approval_session_facts.rs"]
mod session_facts;
pub use native_approval_store_commit::{FixtureCommittedApply, FixtureHolderOffer};
pub(super) use session_facts::FIXTURE_WORKSPACE;
pub use session_facts::StoredSessionFacts;

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(1);

pub struct StoreClock(AtomicI64);

impl StoreClock {
    pub fn set_millis(&self, value: i64) {
        self.0.store(value, Ordering::Relaxed);
    }
}

impl Clock for StoreClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0.load(Ordering::Relaxed))
    }
}

struct StoreFixtureIds<'fixture>(&'fixture NativeApprovalStoreFixture);

impl IdSource for StoreFixtureIds<'_> {
    fn next_id(&mut self) -> uuid::Uuid {
        let number = self.0.ids.fetch_add(1, Ordering::Relaxed);
        if self.0.clock_ids.load(Ordering::Relaxed) {
            // Match ClockIds at the epoch and during rollback. Keep the deterministic suffix.
            let millis = u128::try_from(self.0.clock.now().unix_millis()).unwrap_or(0);
            uuid::Uuid::from_u128((millis << 80) | 0x7000_8000_0000_0000_0000 | u128::from(number))
        } else {
            uuid::Uuid::from_u128(0x019a_c19f_aa00_7000_8000_0000_0000_0000 + u128::from(number))
        }
    }
}

#[derive(Debug, Default)]
pub struct ApprovalTransactionEvidence {
    pub sql_reads: Vec<&'static str>,
    pub sql_writes: Vec<(&'static str, u64)>,
    pub session_route_reads: Vec<ApprovalSession>,
    pub session_liveness_reads: Vec<ApprovalSession>,
}

pub struct NativeApprovalTransaction {
    organization_id: OrganizationId,
    transaction: Transaction<'static, Sqlite>,
    sampled: SyncTime,
    fail_after_write: Option<usize>,
    read_fault: Option<ReadCellFault>,
    evidence: ApprovalTransactionEvidence,
}

/// Replaces one cell of the single row a named query returns, once, after passing over
/// the first `skip` reads of that query.
pub(super) struct ReadCellFault {
    pub statement: &'static str,
    pub skip: usize,
    pub column: &'static str,
    pub replacement: SqlValue,
}

impl ReadCellFault {
    /// A fault that replaces the cell with text.
    pub fn text(
        statement: &'static str,
        skip: usize,
        column: &'static str,
        text: impl Into<String>,
    ) -> Self {
        Self {
            statement,
            skip,
            column,
            replacement: SqlValue::Text(text.into()),
        }
    }

    fn replace_cell(self, outcome: &mut ReadOutcome) {
        let column = outcome
            .columns
            .iter()
            .position(|name| name == self.column)
            .expect("the faulted projection must include the faulted column");
        let [row] = outcome.rows.as_mut_slice() else {
            panic!("a read fault requires exactly one returned row");
        };
        let replacement = self.replacement;
        assert_ne!(
            row[column], replacement,
            "fault must change the stored value"
        );
        row[column] = replacement;
    }
}

impl OrganizationTransaction for NativeApprovalTransaction {
    fn organization_id(&self) -> &OrganizationId {
        &self.organization_id
    }
}

impl fleet_signin::ApprovalPersonTransaction for NativeApprovalTransaction {
    fn sample_person_authorization_time(&self) -> Result<SyncTime, StoreFailure> {
        Ok(self.sampled)
    }

    async fn read_person_authorization(
        &mut self,
        statement: Statement,
    ) -> Result<ReadOutcome, StoreFailure> {
        self.read_approval_statement(statement).await
    }
}

fn fixture_organization() -> OrganizationId {
    OrganizationId::try_from("019ac19f-aa00-7000-8000-00000000a100".to_owned()).unwrap()
}

impl CentralTransaction for NativeApprovalTransaction {
    type Database = Sqlite;

    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Self::Database> {
        &mut *self.transaction
    }

    fn rows_affected(result: <Self::Database as sqlx::Database>::QueryResult) -> u64 {
        result.rows_affected()
    }
}

impl ApprovalStoreTransaction for NativeApprovalTransaction {
    async fn approval_grantor_standing(
        &mut self,
        workspace: &workspace_ids::WorkspaceId,
        person: &workspace_ids::PersonId,
    ) -> Result<Option<fleet_approvals::LeaseStanding>, StoreFailure> {
        use fleet_signin::authorization_floor_store as floors;
        let org = self.organization_id.clone();
        let org_rows = self
            .read_approval_statement(floors::organization_floor_statement(org.as_str()))
            .await?;
        let individual_rows = self
            .read_approval_statement(floors::person_floor_statement(
                org.as_str(),
                person.as_str(),
            ))
            .await?;
        let Some((organization, individual)) =
            floors::decode_organization_floor(&org_rows, org.as_str())?.zip(
                floors::decode_person_floor(&individual_rows, org.as_str(), person.as_str())?,
            )
        else {
            return Ok(None);
        };
        let generation:Option<(i64,i64)>=sqlx::query_as("SELECT membership_generation,workspace_auth_epoch FROM workspace_members WHERE workspace_id=? AND person_id=? AND state='active' AND role IN ('workspace_manager','workspace_operator')")
            .bind(workspace.as_str()).bind(person.as_str()).fetch_optional(&mut *self.transaction).await.map_err(sql_failure)?;
        Ok(
            generation.map(|(stored, epoch)| fleet_approvals::LeaseStanding {
                workspace_auth_epoch: std::num::NonZeroU64::new(u64::try_from(epoch).unwrap())
                    .unwrap(),
                organization: organization.revision,
                person: individual.revision,
                membership:
                    workspace_model::workspace_membership::MembershipGeneration::from_stored(stored)
                        .unwrap(),
            }),
        )
    }

    async fn approval_decision_caller(
        &mut self,
        _organization: &OrganizationId,
        actor: &ApprovalActor,
    ) -> Result<ActorIdentityId, StoreFailure> {
        // The fixture uses disjoint issued person and session identities.
        let fixture_id = match actor {
            ApprovalActor::Person(person) => person.as_str(),
            ApprovalActor::Session(session) => session.session_id.as_str(),
        };
        fixture_id
            .parse()
            .map_err(|_| corrupt("fixture_actor_identity"))
    }

    async fn read_approval_statement(
        &mut self,
        statement: Statement,
    ) -> Result<ReadOutcome, StoreFailure> {
        let statement_text = statement.sql;
        self.evidence.sql_reads.push(statement_text);
        let mut outcome = read_native_statement(&mut self.transaction, statement).await?;
        if let Some(fault) = self.read_fault.take_if(|fault| {
            let matched = fault.statement == statement_text;
            let reached = matched && fault.skip == 0;
            fault.skip -= usize::from(matched && !reached);
            reached
        }) {
            fault.replace_cell(&mut outcome);
        }
        Ok(outcome)
    }

    async fn execute_approval_statement(
        &mut self,
        statement: Statement,
    ) -> Result<u64, StoreFailure> {
        let statement_text = statement.sql;
        let rows = bind_statement(statement)
            .execute(&mut *self.transaction)
            .await
            .map_err(sql_failure)?
            .rows_affected();
        self.evidence.sql_writes.push((statement_text, rows));
        if Some(self.evidence.sql_writes.len()) == self.fail_after_write {
            return Err(StoreFailure::Unavailable);
        }
        Ok(rows)
    }

    async fn approval_enrollment_standing(
        &mut self,
        scope: &ApprovalEnrollmentScope,
    ) -> Result<ApprovalEnrollmentStanding, StoreFailure> {
        let standing: Option<String> = sqlx::query_scalar(
            "SELECT standing FROM fixture_enrollments
             WHERE organization_id=?1 AND machine_id=?2 AND enrollment_id=?3",
        )
        .bind(scope.organization_id.as_str())
        .bind(scope.enrollment.machine_id.as_str())
        .bind(scope.enrollment.enrollment_id.as_str())
        .fetch_optional(&mut *self.transaction)
        .await
        .map_err(sql_failure)?;
        match standing.as_deref() {
            Some("live") => Ok(ApprovalEnrollmentStanding::Live),
            Some("ended") => Ok(ApprovalEnrollmentStanding::Ended),
            None => Ok(ApprovalEnrollmentStanding::Unavailable),
            Some(_) => Err(corrupt("fixture_enrollments.standing")),
        }
    }
}

pub struct NativeApprovalStoreFixture {
    workspace: PathBuf,
    pub clock: StoreClock,
    ids: AtomicU64,
    clock_ids: AtomicBool,
    pub(super) vm_steps: Option<std::sync::Arc<AtomicU64>>,
    /// A crash-cut child attaches to its parent's workspace and never removes it.
    owns_workspace: bool,
    armed_crash_cut: std::sync::Mutex<Option<CrashCut>>,
}

impl NativeApprovalStoreFixture {
    pub fn enable_clock_ids(&self) {
        self.clock_ids.store(true, Ordering::Relaxed);
    }

    pub async fn open_fresh() -> Self {
        Self::open_through(i64::MAX).await
    }

    pub(super) async fn open_through(version: i64) -> Self {
        let workspace = std::env::temp_dir().join(format!(
            "fleet-approvals-proof-{}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir(&workspace).unwrap();
        let fixture = Self {
            workspace,
            clock: StoreClock(AtomicI64::new(0)),
            ids: AtomicU64::new(1_000_000),
            clock_ids: AtomicBool::new(false),
            vm_steps: None,
            owns_workspace: true,
            armed_crash_cut: std::sync::Mutex::new(None),
        };
        let pool = fixture.reopen_pool().await;
        let catalog = fleet_storage_schema::workspace_migrations::central_migrator();
        sqlx::migrate::Migrator::with_migrations(
            catalog
                .iter()
                .filter(|m| m.version <= version)
                .cloned()
                .collect(),
        )
        .run(&pool)
        .await
        .unwrap();
        sqlx::raw_sql(include_str!("../fixtures/approval_authority_records.sql"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO directory_workspaces (workspace_id, name, state, created_at, updated_at)
             VALUES (?1, 'Approval fixture workspace', 'active', ?2, ?2)",
        )
        .bind(FIXTURE_WORKSPACE)
        .bind("1970-01-01T00:00:00.000Z")
        .execute(&pool)
        .await
        .unwrap();
        // The fixture's deciding persons (11 and 12) approve in the fixture workspace
        // (`initiative/D123`), stored as `JoinWorkspaceAsOwner` and an invite store them.
        sqlx::query(
            "INSERT INTO workspace_members (membership_id, workspace_id, person_id, role, state,
                 membership_generation, added_via, added_by_person_id, removed_at,
                 removed_by_person_id, created_at, updated_at)
             VALUES
             ('019ac19f-aa00-7000-8000-00000000a1f1', ?1, '019ac19f-aa00-7000-8000-00000000000b',
              'workspace_manager', 'active', 1, 'owner_self_join',
              '019ac19f-aa00-7000-8000-00000000000b', NULL, NULL, ?2, ?2),
             ('019ac19f-aa00-7000-8000-00000000a1f2', ?1, '019ac19f-aa00-7000-8000-00000000000c',
              'workspace_operator', 'active', 1, 'invite',
              '019ac19f-aa00-7000-8000-00000000000b', NULL, NULL, ?2, ?2)",
        )
        .bind(FIXTURE_WORKSPACE)
        .bind("1970-01-01T00:00:00.000Z")
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;
        fixture
    }

    pub(super) async fn provision_organization(&self) {
        self.alter_fixture(
            "INSERT OR IGNORE INTO signin_organization_identity
             VALUES ('019ac19f-aa00-7000-8000-00000000a100', 'fixture', 1, 1)",
        )
        .await;
    }

    pub fn database_path(&self) -> PathBuf {
        self.workspace.join("approvals.sqlite")
    }

    pub(super) async fn reopen_pool(&self) -> SqlitePool {
        let options = SqliteConnectOptions::new()
            .filename(self.database_path())
            .create_if_missing(true)
            .foreign_keys(true);
        let mut pool = SqlitePoolOptions::new().max_connections(1);
        if let Some(steps) = self.vm_steps.clone() {
            pool = pool.after_connect(move |connection, _| {
                let steps = steps.clone();
                Box::pin(async move {
                    connection
                        .lock_handle()
                        .await?
                        .set_progress_handler(1, move || {
                            steps.fetch_add(1, Ordering::Relaxed);
                            true
                        });
                    Ok(())
                })
            });
        }
        pool.connect_with(options).await.unwrap()
    }

    pub async fn apply<Reply>(
        &self,
        fail_after_write: Option<usize>,
        run_command: impl AsyncFnOnce(
            &mut ApprovalApplyingStore<'_, NativeApprovalTransaction, StoredSessionFacts>,
        )
            -> Result<PendingApprovalReply<Reply>, ApprovalApplyFailure>,
    ) -> (
        Result<FixtureCommittedApply<Reply>, ApprovalApplyFailure>,
        ApprovalTransactionEvidence,
    ) {
        let (committed, evidence) = self.commit_pending(fail_after_write, run_command).await;
        (committed.map(Self::fixture_reply), evidence)
    }

    pub(super) async fn apply_with_read_fault<Reply>(
        &self,
        fault: ReadCellFault,
        run_command: impl AsyncFnOnce(
            &mut ApprovalApplyingStore<'_, NativeApprovalTransaction, StoredSessionFacts>,
        )
            -> Result<PendingApprovalReply<Reply>, ApprovalApplyFailure>,
    ) -> (
        Result<FixtureCommittedApply<Reply>, ApprovalApplyFailure>,
        ApprovalTransactionEvidence,
    ) {
        let (committed, evidence) = self
            .commit_pending_with_read_fault(None, Some(fault), run_command)
            .await;
        (committed.map(Self::fixture_reply), evidence)
    }

    pub(super) fn fixture_reply<Reply>(
        (proof, (reply, holder_effects)): (
            ApprovalCommitProof,
            (PendingApprovalReply<Reply>, PendingApprovalEffects),
        ),
    ) -> FixtureCommittedApply<Reply> {
        FixtureCommittedApply {
            reply: reply.take_fixture_reply(&proof).unwrap(),
            ending_offers: holder_effects
                .release(&proof)
                .unwrap()
                .endings
                .into_iter()
                .map(|offer| {
                    let holder = ApprovalHolderAdmission::for_fixture_scope(offer.holder_address());
                    FixtureHolderOffer {
                        request: offer.take_for_holder(&holder).unwrap(),
                    }
                })
                .collect(),
        }
    }

    pub async fn commit_pending<Reply>(
        &self,
        fail_after_write: Option<usize>,
        run_command: impl AsyncFnOnce(
            &mut ApprovalApplyingStore<'_, NativeApprovalTransaction, StoredSessionFacts>,
        )
            -> Result<PendingApprovalReply<Reply>, ApprovalApplyFailure>,
    ) -> (
        Result<
            (
                ApprovalCommitProof,
                (PendingApprovalReply<Reply>, PendingApprovalEffects),
            ),
            ApprovalApplyFailure,
        >,
        ApprovalTransactionEvidence,
    ) {
        self.commit_pending_with_read_fault(fail_after_write, None, run_command)
            .await
    }

    async fn commit_pending_with_read_fault<Reply>(
        &self,
        fail_after_write: Option<usize>,
        read_fault: Option<ReadCellFault>,
        run_command: impl AsyncFnOnce(
            &mut ApprovalApplyingStore<'_, NativeApprovalTransaction, StoredSessionFacts>,
        )
            -> Result<PendingApprovalReply<Reply>, ApprovalApplyFailure>,
    ) -> (
        Result<
            (
                ApprovalCommitProof,
                (PendingApprovalReply<Reply>, PendingApprovalEffects),
            ),
            ApprovalApplyFailure,
        >,
        ApprovalTransactionEvidence,
    ) {
        self.commit_on_loan(
            fail_after_write,
            read_fault,
            async |transaction, commit, ids| {
                let mut store = ApprovalApplyingStore::new(
                    &commit,
                    transaction,
                    &StoredSessionFacts,
                    &self.clock,
                    ids,
                );
                let reply = run_command(&mut store).await?;
                Ok((reply, store.finish_effects()))
            },
        )
        .await
    }

    pub(super) async fn apply_on_loan<Output>(
        &self,
        fail_after_write: Option<usize>,
        run_command: impl AsyncFnOnce(
            &mut NativeApprovalTransaction,
            ApprovalCommitScope,
            &mut dyn IdSource,
        ) -> Result<Output, ApprovalApplyFailure>,
    ) -> (
        Result<(ApprovalCommitProof, Output), ApprovalApplyFailure>,
        ApprovalTransactionEvidence,
    ) {
        self.commit_on_loan(fail_after_write, None, run_command)
            .await
    }

    pub(super) async fn apply_on_loan_with_read_fault<Output>(
        &self,
        fault: ReadCellFault,
        run_command: impl AsyncFnOnce(
            &mut NativeApprovalTransaction,
            ApprovalCommitScope,
            &mut dyn IdSource,
        ) -> Result<Output, ApprovalApplyFailure>,
    ) -> Result<(ApprovalCommitProof, Output), ApprovalApplyFailure> {
        self.commit_on_loan(None, Some(fault), run_command).await.0
    }

    async fn commit_on_loan<Output>(
        &self,
        fail_after_write: Option<usize>,
        read_fault: Option<ReadCellFault>,
        run_command: impl AsyncFnOnce(
            &mut NativeApprovalTransaction,
            ApprovalCommitScope,
            &mut dyn IdSource,
        ) -> Result<Output, ApprovalApplyFailure>,
    ) -> (
        Result<(ApprovalCommitProof, Output), ApprovalApplyFailure>,
        ApprovalTransactionEvidence,
    ) {
        let mut evidence = ApprovalTransactionEvidence::default();
        let committed = complete_approval_commit(NativeApprovalCommit {
            fixture: self,
            fail_after_write,
            read_fault,
            crash_cut: self.take_crash_cut(),
            run_command,
            evidence: &mut evidence,
        })
        .await;

        (committed, evidence)
    }

    pub async fn store_enrollment(&self, holder: &ApprovalHolderScope, standing: &str) {
        let pool = self.reopen_pool().await;
        sqlx::query(
            "INSERT INTO fixture_enrollments VALUES (?1,?2,?3,?4)
             ON CONFLICT (organization_id,machine_id,enrollment_id) DO UPDATE SET standing=excluded.standing",
        )
        .bind(holder.organization_id.as_str())
        .bind(holder.run.enrollment.machine_id.as_str())
        .bind(holder.run.enrollment.enrollment_id.as_str())
        .bind(standing)
        .execute(&pool).await.unwrap();
        pool.close().await;
    }

    pub async fn inspect_rows(&self, query: &'static str) -> Vec<String> {
        let pool = self.reopen_pool().await;
        let result = sqlx::query_scalar(query).fetch_all(&pool).await.unwrap();
        pool.close().await;
        result
    }

    pub(super) async fn read_authority_statement(
        database: &std::path::Path,
        statement: Statement,
    ) -> Result<ReadOutcome, StoreFailure> {
        use sqlx::Connection;
        let options = SqliteConnectOptions::new()
            .filename(database)
            .read_only(true);
        let mut connection = sqlx::SqliteConnection::connect_with(&options)
            .await
            .map_err(sql_failure)?;
        let result = read_native_statement(&mut connection, statement).await;
        connection.close().await.map_err(sql_failure)?;
        result
    }

    pub async fn alter_fixture(&self, sql: &'static str) {
        let pool = self.reopen_pool().await;
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        pool.close().await;
    }
}

impl Drop for NativeApprovalStoreFixture {
    fn drop(&mut self) {
        if self.owns_workspace {
            let _ = std::fs::remove_dir_all(&self.workspace);
        }
    }
}

fn sql_failure(error: sqlx::Error) -> StoreFailure {
    eprintln!("approval test statement rejected: {error}");
    StoreFailure::Unavailable
}

async fn read_native_statement(
    connection: &mut sqlx::SqliteConnection,
    statement: Statement,
) -> Result<ReadOutcome, StoreFailure> {
    let query = bind_statement(statement);
    let rows = query.fetch_all(connection).await.map_err(sql_failure)?;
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
