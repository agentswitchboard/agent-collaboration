//! Store fault-injection wrapper and seeding loans for `approval_saturation_hegel_test.rs`.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use approval_request_protocol::{
    ApprovalOffer, Label, OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect,
    OptionLifetime, ProviderHolder, Raise, RouterRunId, Title,
};
use central_storage::{ReadOutcome, Statement, StoreFailure};
use collaboration_central_core::ValidatedMachineConnection;
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalActor, ApprovalApplyingStore, ApprovalEnrollment,
    ApprovalEnrollmentScope, ApprovalEnrollmentStanding, ApprovalHolderAdmission, ApprovalSession,
    ApprovalStoreTransaction,
};
use fleet_identity_protocol::OrganizationId;
use fleet_lent_transaction::{CentralTransaction, OrganizationTransaction};
use sqlx::Sqlite;
use workspace_ids::{ActorIdentityId, ApprovalRequestId, CentralSessionId};

use crate::{
    ApprovalAlarmPublication, ApprovalTransactionFailure, ApprovalTransactionFuture,
    CommittedApprovalApply, EngineAlarmMarking, OrganizationApprovalTransactions,
    approval_dispatch::{ApprovalApplyingClock, ApprovalApplyingIds},
    composition_test_store::{CompositionStore, CountingIds, TestLoan},
};

#[derive(Default)]
struct ReadFaultState {
    read_calls: AtomicUsize,
    fail_on_read: AtomicUsize,
    saw_read_failure: AtomicBool,
}

impl ReadFaultState {
    fn arm_single_failure(&self, on_read: usize) {
        self.read_calls.store(0, Ordering::SeqCst);
        self.fail_on_read.store(on_read, Ordering::SeqCst);
    }

    fn disarm_failure(&self) {
        self.fail_on_read.store(0, Ordering::SeqCst);
    }

    fn should_fail_recovery_read(&self) -> bool {
        let call = self.read_calls.fetch_add(1, Ordering::SeqCst) + 1;
        let target = self.fail_on_read.load(Ordering::SeqCst);
        let should_fail = target != 0
            && call == target
            && self
                .fail_on_read
                .compare_exchange(target, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok();
        if should_fail {
            self.saw_read_failure.store(true, Ordering::SeqCst);
        }
        should_fail
    }
}

pub(crate) struct FaultyStoreTx {
    store: Arc<CompositionStore>,
    fault: Arc<ReadFaultState>,
}

impl FaultyStoreTx {
    pub(crate) fn no_fault(store: Arc<CompositionStore>) -> Self {
        Self {
            store,
            fault: Arc::new(ReadFaultState::default()),
        }
    }

    pub(crate) fn arm_single_failure(&self, on_read: usize) {
        self.fault.arm_single_failure(on_read);
    }

    pub(crate) fn disarm_failure(&self) {
        self.fault.disarm_failure();
    }

    pub(crate) fn saw_read_failure(&self) -> bool {
        self.fault.saw_read_failure.load(Ordering::SeqCst)
    }
}

pub(crate) struct FaultyLoan {
    inner: TestLoan,
    fault: Arc<ReadFaultState>,
}

impl EngineAlarmMarking for FaultyLoan {
    fn mark_engine_alarm_dirty(&mut self) {
        self.inner.mark_engine_alarm_dirty();
    }
}

impl CentralTransaction for FaultyLoan {
    type Database = Sqlite;

    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        self.inner.executor()
    }

    fn rows_affected(result: sqlx::sqlite::SqliteQueryResult) -> u64 {
        TestLoan::rows_affected(result)
    }
}

impl OrganizationTransaction for FaultyLoan {
    fn organization_id(&self) -> &OrganizationId {
        self.inner.organization_id()
    }
}

impl ApprovalStoreTransaction for FaultyLoan {
    async fn read_approval_statement(
        &mut self,
        statement: Statement,
    ) -> Result<ReadOutcome, StoreFailure> {
        if statement.sql.contains("requests.approval_row_id > ?7")
            && self.fault.should_fail_recovery_read()
        {
            return Err(StoreFailure::Unavailable);
        }
        self.inner.read_approval_statement(statement).await
    }

    async fn execute_approval_statement(
        &mut self,
        statement: Statement,
    ) -> Result<u64, StoreFailure> {
        self.inner.execute_approval_statement(statement).await
    }

    async fn approval_enrollment_standing(
        &mut self,
        scope: &ApprovalEnrollmentScope,
    ) -> Result<ApprovalEnrollmentStanding, StoreFailure> {
        self.inner.approval_enrollment_standing(scope).await
    }

    async fn approval_decision_caller(
        &mut self,
        organization: &OrganizationId,
        actor: &ApprovalActor,
    ) -> Result<ActorIdentityId, StoreFailure> {
        self.inner
            .approval_decision_caller(organization, actor)
            .await
    }
}

impl OrganizationApprovalTransactions for FaultyStoreTx {
    type Transaction<'connection> = FaultyLoan;

    fn apply_approval<Output: Send + 'static>(
        &self,
        _organization: OrganizationId,
        _alarm: ApprovalAlarmPublication,
        apply: impl for<'loan, 'connection> FnOnce(
            &'loan mut Self::Transaction<'connection>,
        ) -> ApprovalTransactionFuture<'loan, Output>
        + Send
        + 'static,
    ) -> impl Future<Output = Result<CommittedApprovalApply<Output>, ApprovalTransactionFailure>> + Send
    {
        let store = Arc::clone(&self.store);
        let fault = Arc::clone(&self.fault);
        async move {
            let mut loan = FaultyLoan {
                inner: store.loan().await,
                fault,
            };
            let output = apply(&mut loan)
                .await
                .map_err(ApprovalTransactionFailure::RolledBack)?;
            loan.inner.commit().await;
            Ok(CommittedApprovalApply {
                output,
                publication_failure: None,
            })
        }
    }
}

pub(crate) struct SeedBurstLoan<'a> {
    pub(crate) loan: &'a mut TestLoan,
    pub(crate) machine: ValidatedMachineConnection,
    pub(crate) run: RouterRunId,
    pub(crate) ending_session: CentralSessionId,
    pub(crate) notice_session: CentralSessionId,
    pub(crate) ending_count: usize,
    pub(crate) notice_count: usize,
}

impl<'a> fleet_approvals::ApprovalCommitOwner<Vec<ApprovalRequestId>> for SeedBurstLoan<'a> {
    type Error = fleet_approvals::ApprovalApplyFailure;
    type Commit = Pin<
        Box<
            dyn Future<
                    Output = Result<Vec<ApprovalRequestId>, fleet_approvals::ApprovalApplyFailure>,
                > + 'a,
        >,
    >;

    fn apply_and_commit(self, scope: fleet_approvals::ApprovalCommitScope) -> Self::Commit {
        Box::pin(async move {
            let ids = CountingIds::default();
            let clock =
                ApprovalApplyingClock(fleet_runtime_ports::SyncTime::from_unix_millis(3_000));
            let mut row_ids = ApprovalApplyingIds(&ids);
            let mut store = ApprovalApplyingStore::new(
                &scope,
                self.loan,
                &ActorApprovalSessionFacts,
                &clock,
                &mut row_ids,
            );
            let holder = ApprovalHolderAdmission::for_connection(&self.machine, self.run.clone());
            let mut expected = Vec::with_capacity(self.ending_count);
            for ordinal in 1..=u16::try_from(self.ending_count).unwrap() {
                let req_id: ApprovalRequestId =
                    format!("019ac19f-aa00-7000-8000-00000003{ordinal:04x}")
                        .parse()
                        .unwrap();
                expected.push(req_id.clone());
                let raise = small_raise(req_id, &self.ending_session, &self.run, "Burst ending");
                let _ = store.raise_from_holder(&holder, Box::new(raise)).await?;
            }
            for ordinal in 1..=u16::try_from(self.notice_count).unwrap() {
                let req_id: ApprovalRequestId =
                    format!("019ac19f-aa00-7000-8000-00000004{ordinal:04x}")
                        .parse()
                        .unwrap();
                let raise = small_raise(
                    req_id,
                    &self.notice_session,
                    &self.run,
                    "Interleaved notice",
                );
                let _ = store.raise_from_holder(&holder, Box::new(raise)).await?;
            }
            let _ = store.finish_effects();
            Ok(expected)
        })
    }
}

fn small_raise(
    request_id: ApprovalRequestId,
    session_id: &CentralSessionId,
    run: &RouterRunId,
    title: &str,
) -> Raise {
    Raise::ProviderApproval {
        request_id,
        holder: ProviderHolder {
            session_id: session_id.clone(),
            router_run: run.clone(),
        },
        offer: ApprovalOffer::new(
            Title::new(title).unwrap(),
            None,
            None,
            OfferedOptions::new(vec![OfferedOption {
                id: OfferedOptionId::new(1).unwrap(),
                label: Label::new("Allow").unwrap(),
                effect: OptionEffect::Allow,
                lasts: OptionLifetime::ThisRequest {},
            }])
            .unwrap(),
        )
        .unwrap(),
    }
}

pub(crate) struct EndSessionLoan<'a> {
    pub(crate) loan: &'a mut TestLoan,
    pub(crate) machine: ValidatedMachineConnection,
    pub(crate) ending_session: CentralSessionId,
}

impl<'a> fleet_approvals::ApprovalCommitOwner<fleet_approvals::PendingApprovalEffects>
    for EndSessionLoan<'a>
{
    type Error = fleet_approvals::ApprovalApplyFailure;
    type Commit = Pin<
        Box<
            dyn Future<
                    Output = Result<
                        fleet_approvals::PendingApprovalEffects,
                        fleet_approvals::ApprovalApplyFailure,
                    >,
                > + 'a,
        >,
    >;

    fn apply_and_commit(self, scope: fleet_approvals::ApprovalCommitScope) -> Self::Commit {
        Box::pin(async move {
            let ids = CountingIds::default();
            let clock =
                ApprovalApplyingClock(fleet_runtime_ports::SyncTime::from_unix_millis(4_000));
            let mut row_ids = ApprovalApplyingIds(&ids);
            let mut store = ApprovalApplyingStore::new(
                &scope,
                self.loan,
                &ActorApprovalSessionFacts,
                &clock,
                &mut row_ids,
            );
            let session = ApprovalSession {
                enrollment: ApprovalEnrollment {
                    machine_id: self.machine.machine_id().clone(),
                    enrollment_id: self.machine.enrollment_id().clone(),
                },
                session_id: self.ending_session,
            };
            let _ = store
                .end_approval_session(self.machine.organization_id(), &session)
                .await?;
            Ok(store.finish_effects())
        })
    }
}
