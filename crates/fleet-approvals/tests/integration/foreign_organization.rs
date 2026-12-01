//! The fixture's applying loan presented as another organization's transaction.
//!
//! Store and repository APIs accept any organization transaction. Witnesses use this to
//! hand one of them a transaction whose organization differs from the caller's facts.
use central_storage::{ReadOutcome, Statement, StoreFailure};
use fleet_approvals::{
    ApprovalActor, ApprovalEnrollmentScope, ApprovalEnrollmentStanding, ApprovalStoreTransaction,
};
use fleet_identity_protocol::OrganizationId;
use fleet_lent_transaction::{CentralTransaction, OrganizationTransaction};
use sqlx::Sqlite;
use workspace_ids::ActorIdentityId;

use super::native_approval_store::NativeApprovalTransaction;

pub(super) struct ForeignOrganization<'loan> {
    pub loan: &'loan mut NativeApprovalTransaction,
    pub organization: OrganizationId,
}

impl CentralTransaction for ForeignOrganization<'_> {
    type Database = Sqlite;

    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        self.loan.executor()
    }

    fn rows_affected(result: sqlx::sqlite::SqliteQueryResult) -> u64 {
        result.rows_affected()
    }
}

impl OrganizationTransaction for ForeignOrganization<'_> {
    fn organization_id(&self) -> &OrganizationId {
        &self.organization
    }
}

impl ApprovalStoreTransaction for ForeignOrganization<'_> {
    async fn read_approval_statement(
        &mut self,
        statement: Statement,
    ) -> Result<ReadOutcome, StoreFailure> {
        self.loan.read_approval_statement(statement).await
    }

    async fn execute_approval_statement(
        &mut self,
        statement: Statement,
    ) -> Result<u64, StoreFailure> {
        self.loan.execute_approval_statement(statement).await
    }

    async fn approval_enrollment_standing(
        &mut self,
        scope: &ApprovalEnrollmentScope,
    ) -> Result<ApprovalEnrollmentStanding, StoreFailure> {
        self.loan.approval_enrollment_standing(scope).await
    }

    async fn approval_decision_caller(
        &mut self,
        organization: &OrganizationId,
        actor: &ApprovalActor,
    ) -> Result<ActorIdentityId, StoreFailure> {
        self.loan
            .approval_decision_caller(organization, actor)
            .await
    }
}

/// An organization no fixture row belongs to.
pub(super) fn other_organization() -> OrganizationId {
    OrganizationId::try_from("019ac19f-aa00-7000-8000-00000000a2a0".to_owned()).unwrap()
}
