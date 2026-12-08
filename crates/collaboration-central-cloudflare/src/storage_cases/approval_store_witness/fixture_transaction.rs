use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_approvals::{
    ApprovalActor, ApprovalEnrollment, ApprovalEnrollmentScope, ApprovalEnrollmentStanding,
    ApprovalRouting, ApprovalSession, ApprovalSessionFacts, ApprovalStoreTransaction,
};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use fleet_lent_transaction::{CentralTransaction, OrganizationTransaction};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_durable_object::{Do, DoTransaction};
use std::sync::{Arc, Mutex, PoisonError};
use workspace_ids::{ActorIdentityId, WorkspaceId};

use crate::{statement_store, store_wire::OwnedStatement};

const FIXTURE_WORKSPACE: &str = "019ac1c0-0000-7000-8000-0000000008f0";
const FIXTURE_CREATED_AT: &str = "2026-11-23T00:00:00.000Z";

#[derive(Default)]
pub(super) struct FixtureEvidence {
    pub write_count: usize,
    pub rows_changed: u64,
}

pub(super) struct WorkerApprovalTransaction {
    pub organization_id: OrganizationId,
    pub transaction: DoTransaction,
    pub fail_after_write: Option<usize>,
    pub read_fault: Option<super::fixture_commands::WitnessReadFault>,
    pub evidence: Arc<Mutex<FixtureEvidence>>,
}

impl WorkerApprovalTransaction {
    /// Applies the armed read fault to the first read of its query, once.
    fn fault_read(&mut self, sql: &str, outcome: &mut ReadOutcome) -> Result<(), StoreFailure> {
        if self
            .read_fault
            .as_ref()
            .is_none_or(|fault| fault.query.sql() != sql)
        {
            return Ok(());
        }
        let Some(fault) = self.read_fault.take() else {
            return Ok(());
        };
        let column = outcome
            .columns
            .iter()
            .position(|name| *name == fault.column)
            .ok_or_else(|| corrupt("fixture read fault column"))?;
        let [row] = outcome.rows.as_mut_slice() else {
            return Err(corrupt("fixture read fault requires one row"));
        };
        let cell = row
            .get_mut(column)
            .ok_or_else(|| corrupt("fixture read fault cell"))?;
        if *cell == SqlValue::Null {
            return Err(corrupt("fixture read fault must change the stored cell"));
        }
        *cell = SqlValue::Null;
        Ok(())
    }

    pub(super) async fn seed_session_workspace(
        &self,
        session: &super::fixture_commands::WitnessSession,
    ) -> Result<(), sqlx::Error> {
        sqlx::query("INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?1,'Approval fixture','active',?2,?2) ON CONFLICT (workspace_id) DO NOTHING")
            .bind(FIXTURE_WORKSPACE)
            .bind(FIXTURE_CREATED_AT)
            .execute(&self.transaction)
            .await?;
        sqlx::query("INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?1,'session',?2,?2) ON CONFLICT (actor_id) DO NOTHING")
            .bind(session.session_id.as_str())
            .bind(FIXTURE_CREATED_AT)
            .execute(&self.transaction)
            .await?;
        sqlx::query("INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?1,?2,?3,?1,?2,?3,?1,1,?4,'claude','ordinary','external','fixture','confirmed','active',?5,?5,?5) ON CONFLICT (central_session_id) DO NOTHING")
            .bind(session.session_id.as_str())
            .bind(session.machine.as_str())
            .bind(session.enrollment.as_str())
            .bind(FIXTURE_WORKSPACE)
            .bind(FIXTURE_CREATED_AT)
            .execute(&self.transaction)
            .await?;
        Ok(())
    }
}

impl OrganizationTransaction for WorkerApprovalTransaction {
    fn organization_id(&self) -> &OrganizationId {
        &self.organization_id
    }
}

impl CentralTransaction for WorkerApprovalTransaction {
    type Database = Do;

    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Do> {
        &self.transaction
    }

    fn rows_affected(result: <Do as sqlx::Database>::QueryResult) -> u64 {
        result.rows_affected()
    }
}

impl ApprovalStoreTransaction for WorkerApprovalTransaction {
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
        let sql = statement.sql;
        let rows = statement_store::bound(&OwnedStatement::from(statement))
            .fetch_all(&self.transaction)
            .await
            .map_err(sql_failure)?;
        let mut outcome = statement_store::read_outcome(&rows)?;
        self.fault_read(sql, &mut outcome)?;
        Ok(outcome)
    }

    async fn execute_approval_statement(
        &mut self,
        statement: Statement,
    ) -> Result<u64, StoreFailure> {
        let rows = statement_store::bound(&OwnedStatement::from(statement))
            .execute(&self.transaction)
            .await
            .map_err(sql_failure)?
            .rows_affected();
        let mut evidence = self.evidence.lock().unwrap_or_else(PoisonError::into_inner);
        evidence.write_count += 1;
        evidence.rows_changed += rows;
        if Some(evidence.write_count) == self.fail_after_write {
            return Err(StoreFailure::Unavailable);
        }
        Ok(rows)
    }

    async fn approval_enrollment_standing(
        &mut self,
        scope: &ApprovalEnrollmentScope,
    ) -> Result<ApprovalEnrollmentStanding, StoreFailure> {
        let standing = sqlx::query_scalar::<Do, String>(
            "SELECT standing FROM fixture_enrollments
             WHERE organization_id=?1 AND machine_id=?2 AND enrollment_id=?3",
        )
        .bind(scope.organization_id.as_str())
        .bind(scope.enrollment.machine_id.as_str())
        .bind(scope.enrollment.enrollment_id.as_str())
        .fetch_optional(&self.transaction)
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

pub(super) struct FixtureSessionFacts;

#[derive(sqlx::FromRow)]
struct StoredSessionRoute {
    parent_machine: Option<String>,
    parent_enrollment: Option<String>,
    parent_session: Option<String>,
}

impl ApprovalSessionFacts<WorkerApprovalTransaction> for FixtureSessionFacts {
    async fn session_initial_route(
        &self,
        transaction: &mut WorkerApprovalTransaction,
        requester: &ApprovalSession,
    ) -> Result<Option<ApprovalRouting>, StoreFailure> {
        let row = sqlx::query_as::<Do, StoredSessionRoute>(
            "SELECT parent_machine, parent_enrollment, parent_session FROM fixture_sessions
             WHERE organization_id=?1 AND machine_id=?2 AND enrollment_id=?3 AND session_id=?4",
        )
        .bind(transaction.organization_id().as_str())
        .bind(requester.enrollment.machine_id.as_str())
        .bind(requester.enrollment.enrollment_id.as_str())
        .bind(requester.session_id.as_str())
        .fetch_optional(&transaction.transaction)
        .await
        .map_err(sql_failure)?;
        row.map(|route| {
            match (
                route.parent_machine,
                route.parent_enrollment,
                route.parent_session,
            ) {
                (None, None, None) => Ok(ApprovalRouting::Owner),
                (Some(machine), Some(enrollment), Some(session)) => Ok(ApprovalRouting::Delegate {
                    admitted_parent: ApprovalSession {
                        enrollment: ApprovalEnrollment {
                            machine_id: machine
                                .parse()
                                .map_err(|_| corrupt("fixture_sessions.parent_machine"))?,
                            enrollment_id: EnrollmentId::try_from(enrollment)
                                .map_err(|_| corrupt("fixture_sessions.parent_enrollment"))?,
                        },
                        session_id: session
                            .parse()
                            .map_err(|_| corrupt("fixture_sessions.parent_session"))?,
                    },
                }),
                _ => Err(corrupt("fixture_sessions.parent_route")),
            }
        })
        .transpose()
    }

    async fn next_approval_parent(
        &self,
        transaction: &mut WorkerApprovalTransaction,
        session: &ApprovalSession,
    ) -> Result<Option<ApprovalSession>, StoreFailure> {
        match self.session_initial_route(transaction, session).await? {
            Some(ApprovalRouting::Owner) => Ok(None),
            Some(ApprovalRouting::Delegate { admitted_parent }) => Ok(Some(admitted_parent)),
            None => Err(corrupt("fixture_sessions.parent_route")),
        }
    }

    async fn session_is_live(
        &self,
        transaction: &mut WorkerApprovalTransaction,
        session: &ApprovalSession,
    ) -> Result<bool, StoreFailure> {
        sqlx::query_scalar::<Do, i64>(
            "SELECT EXISTS(SELECT 1 FROM fixture_sessions
             WHERE organization_id=?1 AND machine_id=?2 AND enrollment_id=?3 AND session_id=?4 AND live=1)",
        )
        .bind(transaction.organization_id().as_str())
        .bind(session.enrollment.machine_id.as_str())
        .bind(session.enrollment.enrollment_id.as_str())
        .bind(session.session_id.as_str())
        .fetch_one(&transaction.transaction).await
        .map(|live| live == 1).map_err(sql_failure)
    }

    async fn live_session_workspace(
        &self,
        transaction: &mut WorkerApprovalTransaction,
        session: &ApprovalSession,
    ) -> Result<Option<WorkspaceId>, StoreFailure> {
        if !self.session_is_live(transaction, session).await? {
            return Ok(None);
        }
        FIXTURE_WORKSPACE
            .parse()
            .map(Some)
            .map_err(|_| corrupt("fixture_sessions.workspace_id"))
    }
}

fn sql_failure(error: sqlx::Error) -> StoreFailure {
    worker::console_warn!("approvals fixture SQL: {error}");
    StoreFailure::Unavailable
}
