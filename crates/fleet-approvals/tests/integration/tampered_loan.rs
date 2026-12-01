//! The fixture's applying loan with one fact it reports changed.
//!
//! Each store guard below protects against a lent transaction that disagrees with the
//! facts the caller was admitted on, or with the rows SQL is allowed to return. A
//! `TamperedLoan` keeps the real SQLite transaction and changes exactly one of those
//! reports, so a witness reaches the guard without editing production code.
use std::sync::atomic::{AtomicUsize, Ordering};

use central_storage::{ReadOutcome, Statement, StoreFailure};
use fleet_approvals::{
    ApprovalActor, ApprovalEnrollmentScope, ApprovalEnrollmentStanding, ApprovalStoreTransaction,
};
use fleet_identity_protocol::OrganizationId;
use fleet_lent_transaction::{CentralTransaction, OrganizationTransaction};
use fleet_runtime_ports::SyncTime;
use sqlx::Sqlite;
use workspace_ids::ActorIdentityId;

use super::native_approval_store::NativeApprovalTransaction;

pub(super) struct TamperedLoan<'loan> {
    loan: &'loan mut NativeApprovalTransaction,
    lookups: AtomicUsize,
    /// Reported on exactly this organization lookup, counted from zero.
    foreign_lookup: Option<(usize, OrganizationId)>,
    /// This read returns its last row twice, after passing over `skip` reads of it.
    repeated_row: Option<(&'static str, usize)>,
    /// Added to the row count of every write.
    extra_rows_changed: u64,
    /// This read answers every repeat with its first outcome, as a store that cannot see
    /// its own writes would.
    stale_read: Option<(&'static str, Option<ReadOutcome>)>,
}

impl<'loan> TamperedLoan<'loan> {
    pub(super) fn new(loan: &'loan mut NativeApprovalTransaction) -> Self {
        Self {
            loan,
            lookups: AtomicUsize::new(0),
            foreign_lookup: None,
            repeated_row: None,
            extra_rows_changed: 0,
            stale_read: None,
        }
    }

    pub(super) fn answering_from_first_read(mut self, statement: &'static str) -> Self {
        self.stale_read = Some((statement, None));
        self
    }

    pub(super) fn reporting_organization(mut self, lookup: usize, other: OrganizationId) -> Self {
        self.foreign_lookup = Some((lookup, other));
        self
    }

    pub(super) fn repeating_last_row(mut self, statement: &'static str, skip: usize) -> Self {
        self.repeated_row = Some((statement, skip));
        self
    }

    pub(super) fn adding_changed_rows(mut self, extra: u64) -> Self {
        self.extra_rows_changed = extra;
        self
    }
}

impl CentralTransaction for TamperedLoan<'_> {
    type Database = Sqlite;

    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        self.loan.executor()
    }

    fn rows_affected(result: sqlx::sqlite::SqliteQueryResult) -> u64 {
        result.rows_affected()
    }
}

impl OrganizationTransaction for TamperedLoan<'_> {
    fn organization_id(&self) -> &OrganizationId {
        let lookup = self.lookups.fetch_add(1, Ordering::Relaxed);
        match &self.foreign_lookup {
            Some((foreign, other)) if *foreign == lookup => other,
            _ => self.loan.organization_id(),
        }
    }
}

impl ApprovalStoreTransaction for TamperedLoan<'_> {
    async fn read_approval_statement(
        &mut self,
        statement: Statement,
    ) -> Result<ReadOutcome, StoreFailure> {
        let text = statement.sql;
        if let Some((stale, Some(first))) = &self.stale_read
            && *stale == text
        {
            return Ok(first.clone());
        }
        let mut outcome = self.loan.read_approval_statement(statement).await?;
        if let Some((stale, first @ None)) = &mut self.stale_read
            && *stale == text
        {
            *first = Some(outcome.clone());
        }
        if let Some((repeated, skip)) = &mut self.repeated_row
            && *repeated == text
        {
            if *skip == 0 {
                let last = outcome
                    .rows
                    .last()
                    .cloned()
                    .expect("the repeated read must return a row");
                outcome.rows.push(last);
                self.repeated_row = None;
            } else {
                *skip -= 1;
            }
        }
        Ok(outcome)
    }

    async fn execute_approval_statement(
        &mut self,
        statement: Statement,
    ) -> Result<u64, StoreFailure> {
        let changed = self.loan.execute_approval_statement(statement).await?;
        Ok(changed + self.extra_rows_changed)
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

impl fleet_signin::ApprovalPersonTransaction for TamperedLoan<'_> {
    fn sample_person_authorization_time(&self) -> Result<SyncTime, StoreFailure> {
        self.loan.sample_person_authorization_time()
    }

    async fn read_person_authorization(
        &mut self,
        statement: Statement,
    ) -> Result<ReadOutcome, StoreFailure> {
        self.loan.read_person_authorization(statement).await
    }
}
