//! Organization feature composition over one Fleet runtime.
pub(crate) mod engine_admin_dispatch;
pub(crate) mod engine_dispatch;
mod mcp_dispatch;
pub(crate) mod mcp_portal_entry;
mod reply_due_candidate;
mod s4a_dispatch;
mod s4b_dispatch;

use crate::person_approval_application::{PersonApprovalAnswer, PersonApprovalApplication};
use crate::{ApplyingRequestFailure, ValidatedMachineConnection, WorkspaceCaller};
use central_link_protocol::{
    LinkRequest, MacCall, MacLinkRpc, ReplyPayload, RequestPayload, SessionAdmissionApproved,
    SessionAdmissionApprovedRpc, SessionAdmissionApprovedTarget,
};
use central_storage::StoreFailure;
use fleet_contracts::MailDeliveryReady;
use fleet_identity_protocol::{EnrollmentId, OrganizationId, SessionProofRefusal};
use fleet_rpc::Envelope;
use fleet_runtime::{FleetRuntime, TurnGuard};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_workspace_access::WorkspaceAccess;
use std::sync::Arc;
use workspace_ids::{MachineId, SessionApprovalId};
use workspace_model::RefusalReason;

/// The live wake signal a fresh session admission approval may release after commit.
pub struct CommittedSessionAdmissionApproval {
    pub organization_id: OrganizationId,
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
    pub approval_id: SessionApprovalId,
}

impl CommittedSessionAdmissionApproval {
    pub fn into_mac_call(self) -> MacCall {
        SessionAdmissionApprovedRpc::request(Envelope {
            target: SessionAdmissionApprovedTarget {
                organization_id: self.organization_id,
                machine_id: self.machine_id,
                enrollment_id: self.enrollment_id,
            },
            body: SessionAdmissionApproved {
                approval_id: self.approval_id,
            },
        })
    }
}

/// Composes one Fleet runtime with the retained organization features.
pub struct WorkspaceRuntime<Host: CentralStore, Stores: WorkspaceStores> {
    pub(crate) direct_messages: Arc<dyn fleet_mail::DirectMessageStore>,
    pub(crate) drain: fleet_engine::DueDrain,
    pub(crate) yield_pass:
        fn() -> futures_util::future::BoxFuture<'static, Result<(), StoreFailure>>,
    pub(crate) publication_retry_owned: bool,
    pub(crate) execution: FleetRuntime<Host, Stores>,
    pub(crate) organization_roster: Option<Arc<dyn fleet_signin::OrganizationRosterRecorder>>,
    pub(crate) stamp_store: Arc<dyn fleet_signin::stamp_store::StampStore>,
    pub(crate) mail_claim_retired: Arc<dyn Fn(fleet_contracts::MailClaimRetired) + Send + Sync>,
    pub(crate) mail_delivery_ready: Arc<dyn Fn(MailDeliveryReady) + Send + Sync>,
    pub(crate) mail_backlog_ready: Arc<dyn Fn(crate::MovedSessionBacklog) + Send + Sync>,
    pub(crate) person_revision_committed:
        Arc<dyn Fn(central_person_link::PersonRevision) + Send + Sync>,
    pub(crate) enrollment_invalidated:
        Arc<dyn Fn(fleet_contracts::EnrollmentInvalidation) + Send + Sync>,
    pub(crate) machine_change_notice:
        Arc<dyn Fn(crate::CommittedMachineChangeNotice) + Send + Sync>,
    pub(crate) session_admission_approved:
        Arc<dyn Fn(CommittedSessionAdmissionApproval) + Send + Sync>,
    pub(crate) approval_delivery_completion:
        Option<Arc<dyn Fn(crate::LinkCallCompletion) + Send + Sync>>,
    pub(crate) link_call_dispatcher: Option<Arc<dyn crate::CentralLinkDispatcher>>,
    #[cfg(feature = "test-support")]
    pub(crate) fixture_link_calls: bool,
    pub(crate) person_approval_transactions: Option<Arc<dyn crate::PersonApprovalTransactions>>,
    /// The host's transaction loan for due S4b schedules and runs.
    pub(crate) s4b_schedules: Option<Arc<dyn crate::S4bScheduleTransactions>>,
    /// The host's transaction loan for S4a wakes; without it, due S4a rows fail as Central
    /// store failures and nothing fires.
    pub(crate) s4a_wakes: Option<Arc<dyn crate::S4aWakeTransactions>>,
    pub(crate) signin_authority: crate::organization_authority_cache::OrganizationAuthority,
    /// The host's ticket signing-key custody (`sessions/DEL-23`).
    pub(crate) ticket_custody: Option<Arc<dyn crate::ticket_authority_feed::TicketCustodyPort>>,
    pub(crate) live_changes: Arc<crate::LiveChanges>,
    /// Wakes the host's open ticket authority sessions after a commit.
    pub(crate) revocation_feed_advanced: Arc<dyn Fn() + Send + Sync>,
    /// A test's hold on that wake: `(held, a wake arrived while held)`.
    #[cfg(feature = "test-support")]
    pub(crate) revocation_feed_wake_hold: std::sync::Mutex<(bool, bool)>,
    #[cfg(feature = "test-support")]
    pub(crate) machine_restore_failure:
        std::sync::Mutex<Option<(usize, central_storage::StoreFailure)>>,
    #[cfg(feature = "test-support")]
    pub(crate) held_machine_restore_failure:
        std::sync::Mutex<Option<(usize, central_storage::StoreFailure)>>,
    #[cfg(feature = "test-support")]
    idle_renewal_send_failure: std::sync::atomic::AtomicBool,
    #[cfg(feature = "test-support")]
    pub(crate) receipt_probe: std::sync::Mutex<crate::mail_receipt_outcome::ReceiptClaimProbe>,
    #[cfg(feature = "test-support")]
    pub(crate) lose_receipt_answer: std::sync::atomic::AtomicBool,
    #[cfg(feature = "test-support")]
    pub(crate) after_event_calls: std::sync::atomic::AtomicUsize,
    #[cfg(feature = "test-support")]
    pub(crate) mail_admission_failure:
        std::sync::Mutex<crate::mail_delivery_authority::AdmissionFault>,
    #[cfg(feature = "test-support")]
    pub(crate) mail_offer_read_failure: std::sync::atomic::AtomicBool,
    #[cfg(feature = "test-support")]
    mail_offer_write_failure: std::sync::atomic::AtomicBool,
    /// A test's hold on the next governance expiry, just before it commits.
    #[cfg(feature = "test-support")]
    pub(crate) governance_expiry_hold:
        std::sync::Mutex<Option<crate::governance_list_turn::ArmedExpiryHold>>,
}
impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub fn new(
        execution: FleetRuntime<Host, Stores>,
        stamp_store: Arc<dyn fleet_signin::stamp_store::StampStore>,
        direct_messages: Arc<dyn fleet_mail::DirectMessageStore>,
    ) -> Self {
        Self {
            direct_messages,
            drain: Default::default(),
            yield_pass: || Box::pin(std::future::ready(Ok(()))),
            publication_retry_owned: false,
            execution,
            stamp_store,
            organization_roster: None,
            approval_delivery_completion: None,
            link_call_dispatcher: None,
            #[cfg(feature = "test-support")]
            fixture_link_calls: false,
            signin_authority: Default::default(),
            person_approval_transactions: None,
            s4a_wakes: None,
            s4b_schedules: None,
            mail_delivery_ready: Arc::new(|_| {}),
            mail_backlog_ready: Arc::new(|_| {}),
            mail_claim_retired: Arc::new(|_| {}),
            enrollment_invalidated: Arc::new(|_| {}),
            machine_change_notice: Arc::new(|_| {}),
            session_admission_approved: Arc::new(|_| {}),
            person_revision_committed: Arc::new(|_| {}),
            ticket_custody: None,
            live_changes: Arc::default(),
            revocation_feed_advanced: Arc::new(|| {}),
            #[cfg(feature = "test-support")]
            revocation_feed_wake_hold: Default::default(),
            #[cfg(feature = "test-support")]
            machine_restore_failure: Default::default(),
            #[cfg(feature = "test-support")]
            held_machine_restore_failure: Default::default(),
            #[cfg(feature = "test-support")]
            idle_renewal_send_failure: Default::default(),
            #[cfg(feature = "test-support")]
            receipt_probe: Default::default(),
            #[cfg(feature = "test-support")]
            lose_receipt_answer: Default::default(),
            #[cfg(feature = "test-support")]
            after_event_calls: Default::default(),
            #[cfg(feature = "test-support")]
            mail_admission_failure: Default::default(),
            #[cfg(feature = "test-support")]
            mail_offer_read_failure: Default::default(),
            #[cfg(feature = "test-support")]
            mail_offer_write_failure: Default::default(),
            #[cfg(feature = "test-support")]
            governance_expiry_hold: Default::default(),
        }
    }

    pub fn with_live_changes(mut self, changes: Arc<crate::LiveChanges>) -> Self {
        self.live_changes = changes;
        self
    }

    pub fn live_change_scope(&self) -> crate::EventScope<'_> {
        self.live_changes.event()
    }

    pub fn with_alarm_owner(mut self, owner: &fleet_engine::AlarmOwner) -> Self {
        self.drain = owner.drain();
        self
    }

    pub fn with_pass_yield(
        mut self,
        yield_pass: fn() -> futures_util::future::BoxFuture<'static, Result<(), StoreFailure>>,
    ) -> Self {
        self.yield_pass = yield_pass;
        self
    }

    pub fn with_alarm_owner_retry(mut self) -> Self {
        self.publication_retry_owned = true;
        self
    }

    pub fn runtime(&self) -> &FleetRuntime<Host, Stores> {
        &self.execution
    }

    #[cfg(feature = "test-support")]
    pub fn fail_next_idle_renewal_send(&self) {
        self.idle_renewal_send_failure
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(feature = "test-support")]
    pub fn take_idle_renewal_send_failure(&self) -> bool {
        self.idle_renewal_send_failure
            .swap(false, std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(feature = "test-support")]
    pub fn fail_next_mail_offer(&self, before_write: bool) {
        let failure = if before_write {
            &self.mail_offer_read_failure
        } else {
            &self.mail_offer_write_failure
        };
        failure.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(feature = "test-support")]
    pub fn take_mail_offer_write_failure(&self) -> bool {
        self.mail_offer_write_failure
            .swap(false, std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn access(&self) -> WorkspaceAccess<'_, Host, Stores> {
        WorkspaceAccess::new(&self.execution)
    }

    #[cfg(feature = "test-support")]
    pub fn lose_next_provisioning_reply(&self) {
        self.execution.test_faults().arm_lost_provisioning_reply();
    }
    #[cfg(feature = "test-support")]
    pub fn fail_next_issuer_cache(&self, operation: fleet_signin::IssuerCacheOperation) -> bool {
        self.signin_authority
            .check()
            .is_some_and(|verifier| verifier.fail_next_issuer_cache(operation))
    }
    pub fn with_mail_delivery_observer(
        mut self,
        observer: Arc<dyn Fn(MailDeliveryReady) + Send + Sync>,
    ) -> Self {
        self.mail_delivery_ready = observer;
        self
    }

    pub fn with_mail_backlog_observer(
        mut self,
        observer: Arc<dyn Fn(crate::MovedSessionBacklog) + Send + Sync>,
    ) -> Self {
        self.mail_backlog_ready = observer;
        self
    }
    /// Lends the host's organization transactions to S4a wake firing and settlement.
    pub fn with_s4a_wake_transactions(
        mut self,
        transactions: Arc<dyn crate::S4aWakeTransactions>,
    ) -> Self {
        self.s4a_wakes = Some(transactions);
        self
    }
    pub fn with_s4b_schedule_transactions(
        mut self,
        transactions: Arc<dyn crate::S4bScheduleTransactions>,
    ) -> Self {
        self.s4b_schedules = Some(transactions);
        self
    }

    pub fn with_mail_retirement_observer(
        mut self,
        observer: Arc<dyn Fn(fleet_contracts::MailClaimRetired) + Send + Sync>,
    ) -> Self {
        self.mail_claim_retired = observer;
        self
    }

    pub fn with_person_revision_observer(
        mut self,
        observer: Arc<dyn Fn(central_person_link::PersonRevision) + Send + Sync>,
    ) -> Self {
        self.person_revision_committed = observer;
        self
    }

    pub fn with_enrollment_invalidation_observer(
        mut self,
        observer: Arc<dyn Fn(fleet_contracts::EnrollmentInvalidation) + Send + Sync>,
    ) -> Self {
        self.enrollment_invalidated = observer;
        self
    }

    pub(crate) fn publish_wake_changes(&self, changes: Vec<fleet_contracts::WakeChange>) {
        for notice in
            crate::CommittedMachineChangeNotice::for_wakes(self.execution.organization(), changes)
        {
            (self.machine_change_notice)(notice);
        }
    }

    pub fn with_machine_change_notice_observer(
        mut self,
        observer: Arc<dyn Fn(crate::CommittedMachineChangeNotice) + Send + Sync>,
    ) -> Self {
        self.machine_change_notice = observer;
        self
    }

    /// Schedule a best-effort notification while the decision still holds the turn.
    pub fn with_session_admission_approved_observer(
        mut self,
        observer: Arc<dyn Fn(CommittedSessionAdmissionApproval) + Send + Sync>,
    ) -> Self {
        self.session_admission_approved = observer;
        self
    }
    /// Expose answers and hand holder effects off only after the owning transaction commits.
    pub(super) async fn commit_person_approval(
        &self,
        turn: Option<TurnGuard<'_>>,
        application: PersonApprovalApplication,
    ) -> Result<PersonApprovalAnswer, StoreFailure> {
        let transactions = self
            .person_approval_transactions
            .as_deref()
            .ok_or(StoreFailure::Unavailable)?;
        let schedule = self
            .approval_delivery_completion
            .as_ref()
            .ok_or(StoreFailure::Unavailable)?;
        #[cfg(feature = "test-support")]
        let operation_id = application.decide_operation_id().cloned();
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::BeforeSignInSample)
            .await;
        let (proof, applied) = application.commit(transactions).await?;
        #[cfg(feature = "test-support")]
        let reply_was_admitted = applied.is_admitted();
        let publication_failure = applied.publication_failure();
        let (answer, offers) = applied.publish(&proof)?;
        if matches!(answer, PersonApprovalAnswer::Decide(_)) && offers.person_visible_changed {
            self.live_changes
                .mark_committed(central_link_protocol::LiveTopic::Approvals);
        }
        drop(turn);
        if let Some(completion) = transactions.delivery_after_commit(offers) {
            schedule(completion);
        }
        if let Some(reason) = publication_failure {
            return Err(StoreFailure::AlarmUnpublishable { reason });
        }
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::AfterPersonApprovalCommit)
            .await;
        #[cfg(feature = "test-support")]
        if reply_was_admitted
            && operation_id
                .as_ref()
                .is_some_and(|id| self.execution.take_lost_reply(id))
        {
            return Err(StoreFailure::AnswerLost);
        }
        Ok(answer)
    }

    pub fn with_person_approval_transactions(
        mut self,
        transactions: Arc<dyn crate::PersonApprovalTransactions>,
    ) -> Self {
        self.person_approval_transactions = Some(transactions);
        self
    }

    #[must_use]
    pub fn with_organization_roster_recorder(
        mut self,
        recorder: Arc<dyn fleet_signin::OrganizationRosterRecorder>,
    ) -> Self {
        self.organization_roster = Some(recorder);
        self
    }

    pub fn with_sign_in_verification(
        self,
        check: Arc<dyn crate::organization_authority::SignInVerification>,
    ) -> Self {
        self.signin_authority.install_check(check);
        self
    }
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(crate) async fn plan_verified_person_actor(
        &self,
        person: &workspace_ids::PersonId,
        now: workspace_model::Timestamp,
    ) -> Result<fleet_workspace_access::ActorIdentityPlan, StoreFailure> {
        let now = central_engine_model::EngineTime::from_timestamp_millis(now.timestamp_millis())
            .ok_or_else(|| {
            fleet_runtime_ports::workspace_decode_error::corrupt("person actor applying time")
        })?;
        self.link_call_dispatcher
            .as_deref()
            .ok_or(StoreFailure::Unavailable)?
            .plan_verified_person_actor(self.execution.organization(), person, now)
            .await
    }

    pub async fn dispatch_machine_link_request(
        &self,
        connection: ValidatedMachineConnection,
        request: &LinkRequest,
    ) -> fleet_engine::Answer<Result<ReplyPayload, ApplyingRequestFailure>> {
        let caller = match WorkspaceCaller::from_machine_link(
            connection,
            request.caller().clone(),
            request.session_proof().cloned(),
        ) {
            Ok(caller) => caller,
            Err(reason) => {
                return fleet_engine::Answer::plain(Ok(ReplyPayload::workspace_refused(
                    request.payload(),
                    reason,
                )));
            }
        };
        match request.payload() {
            RequestPayload::Workspace(body) => self
                .request_with_authority(&caller, body.clone())
                .await
                .map(|answer| answer.map(ReplyPayload::Workspace)),
            RequestPayload::Mail(body) => self
                .request_central_with_authority(&caller, body.clone())
                .await
                .map(|answer| answer.map(ReplyPayload::Mail)),
        }
    }

    /// Called with the organization turn held through the protected decision.
    pub(crate) async fn authenticate_request_session(
        &self,
        caller: &WorkspaceCaller,
    ) -> Result<Result<Option<crate::CheckedRequestSession>, RefusalReason>, ApplyingRequestFailure>
    {
        #[cfg(feature = "test-support")]
        self.execution
            .test_faults()
            .check_workspace_stage(fleet_runtime::WorkspaceReadStage::Caller)?;
        let (claimed, proof) = match caller.presented_session() {
            Ok(Some(presented)) => presented,
            Ok(None) => return Ok(Ok(None)),
            Err(refusal) => return Ok(Err(refusal)),
        };
        let dispatcher = self
            .link_call_dispatcher
            .as_deref()
            .ok_or(StoreFailure::Unavailable)?;
        dispatcher
            .authenticate_workspace_session(caller.connection(), claimed, proof)
            .await
            .map(|result| {
                result.map(Some).map_err(|reason| match reason {
                    SessionProofRefusal::NoSecret => RefusalReason::NoSessionSecret,
                    SessionProofRefusal::NoSuchSession => RefusalReason::NoSuchSession,
                    SessionProofRefusal::SessionClosed | SessionProofRefusal::SessionEnded => {
                        RefusalReason::SessionEnded
                    }
                    SessionProofRefusal::WrongSecret => RefusalReason::WrongSessionSecret,
                    SessionProofRefusal::WorkspaceNotAllowed => RefusalReason::WorkspaceNotAllowed,
                })
            })
    }

    /// Finish an admitted read, replay, or workspace-owned write before exposing
    /// its answer or handing off the workspace effect.
    pub(crate) async fn confirm_request_session(
        &self,
        confirmation: Option<central_storage::GuardedStatement>,
    ) -> Result<(), StoreFailure> {
        if let Some(statement) = confirmation {
            #[cfg(feature = "test-support")]
            self.execution
                .test_faults()
                .check_workspace_stage(fleet_runtime::WorkspaceReadStage::Confirmation)?;
            crate::central_statement_values::applied(
                self.execution
                    .statement_host()
                    .run_batch(central_storage::StatementBatch {
                        statements: vec![statement],
                        alarm: central_storage::AlarmUpdate::Unchanged,
                    })
                    .await?,
            )?;
        }
        Ok(())
    }
}
