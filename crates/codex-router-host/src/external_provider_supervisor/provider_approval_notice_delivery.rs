#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Delivers Central's id-only approval notices to a parent session's exact live run
//! (`approvals/DEL-15`, M5; rules R52, R53).
//!
//! The notice names a Central session. Its local session comes only from that session's row in
//! `credentials.sqlite`, never by reading the Central id as a local one. A session this Mac
//! does not hold live answers `NotHere`. An idle run gets one id-only prompt, fenced to the run
//! it was resolved on, and `Received` follows its acceptance. A busy run keeps the id in its
//! bounded queue (`provider_session_machines::approval_notice_queue`, the pure policy; this
//! adapter only holds it and runs its watcher), which answers `Kept` until drained as
//! one batched prompt at the run's next idle boundary. A replaced run's queue is dropped, never
//! moved onto the replacement: Central alone keeps unread notices and offers them again. No
//! prompt carries offer content: the parent reads the request itself through the approval
//! tools.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};

use collaboration_protocol::{OperationId, SessionRef};
use futures_util::future::BoxFuture;
use provider_session_machines::{
    SessionGeneration,
    approval_notice_queue::{AfterDrain, BusyNotices, DrainSettlement, NoticeBatch, Retained},
    approval_notice_wake::WakingNotices,
    session_lifecycle_machine::SessionLifecycle,
    session_owner::{OwnerAddress, SessionSnapshot},
    session_turn_machine::SessionTurn,
};
use switchboard_message_custody::handover_notice::NoticeAttemptId;
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery, ApprovalNoticeDeliveryPort, ApprovalRequestId, CentralSessionId,
};
use tokio::sync::watch;

use super::super::{ExternalProviderSupervisor, PromptBusyPolicy, ProviderPromptContentsRequest};
use crate::approval_notice_book::NoticeBook;
use crate::session_owner_notice::{NoticePlacement, NoticeRun, notice_waits_for_session};

#[path = "provider_approval_notice_drain.rs"]
mod drain;
#[path = "provider_approval_notice_settlement.rs"]
mod settlement;
#[path = "provider_approval_notice_wake.rs"]
mod wake;
#[cfg(test)]
use settlement::drain_settlement;
use settlement::{SubmissionEnding, submission_ending};
pub(crate) use wake::{
    ApprovalNoticeWakePort, AwakeTierOfferOutcome, ManagedApprovalNoticePort, TerminalPreLoadCheck,
    WakeSavedStateCheck, WakeSessionLoad, WakeStartMode,
};

/// `credentials.sqlite`, installed once the Host opens it.
pub(crate) use crate::saved_session_program::NoticeCredentials;

/// The exact run a notice was resolved on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ParentRun {
    pub(crate) owner: OwnerAddress,
    pub(crate) generation: SessionGeneration,
}

/// Runs of one session in the order they began. An owner installed later has a later
/// incarnation (the registry mints each as a UUIDv7, which orders by its minting), and within
/// one owner each run takes the last generation plus one. The connection epoch only breaks
/// ties, so the order agrees with equality.
impl Ord for ParentRun {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (
            self.owner.incarnation,
            self.generation,
            self.owner.connection_epoch,
        )
            .cmp(&(
                other.owner.incarnation,
                other.generation,
                other.owner.connection_epoch,
            ))
    }
}

impl PartialOrd for ParentRun {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// A case's pauses inside the notice port, at the points where its state can move under it:
/// the owner replacing or closing the run, the run turning busy, and Central offering a notice
/// again.
#[cfg(any(test, feature = "test-support"))]
pub trait NoticeDeliveryPauses: Send + Sync {
    /// After the notice resolved the parent's run as busy and before it is kept for that run.
    fn before_retain(&self, request_id: &ApprovalRequestId) -> BoxFuture<'static, ()>;

    /// After the watcher took a batch at the run's idle boundary and before its prompt is
    /// submitted.
    fn before_drain_submits(&self, batch: &[ApprovalRequestId]) -> BoxFuture<'static, ()>;

    /// After a batched prompt's submission ended as `settlement` and before the queue records
    /// it.
    fn before_drain_settles(
        &self,
        batch: &[ApprovalRequestId],
        settlement: DrainSettlement,
    ) -> BoxFuture<'static, ()>;

    /// The batch is retained and the wake has chosen a retry.
    fn wake_retry_scheduled(&self, _session: &CentralSessionId) {}

    /// Before a sleeping parent's wake runs load attempt `attempt`.
    fn before_wake_load(
        &self,
        _session: &CentralSessionId,
        _attempt: u32,
    ) -> BoxFuture<'static, ()> {
        Box::pin(std::future::ready(()))
    }

    /// After a sleeping parent's load succeeded and before its batch moves to `BusyNotices`.
    fn before_wake_handoff(
        &self,
        _session: &CentralSessionId,
        _attempt: u32,
    ) -> BoxFuture<'static, ()> {
        Box::pin(std::future::ready(()))
    }
}

/// How many times one notice re-resolves the parent's run after finding it replaced
/// mid-delivery, before answering `Failed` so Central offers it again.
pub(super) const RUN_RESOLUTION_ATTEMPTS: usize = 3;

#[derive(Default)]
pub(super) struct ApprovalNoticeState {
    pub(super) busy: BusyNotices<CentralSessionId, ParentRun, ApprovalRequestId>,
    pub(super) waking: WakingNotices<CentralSessionId, ApprovalRequestId>,
    pub(super) wake_notifiers: BTreeMap<CentralSessionId, Arc<tokio::sync::Notify>>,
}

/// The Host's notice port: shared by every notice, every drain watcher, and every wake.
#[derive(Clone)]
pub(super) struct ApprovalNoticeAdapter(pub(super) Arc<NoticeDelivery>);

pub(super) struct NoticeDelivery {
    pub(super) supervisor: Arc<ExternalProviderSupervisor>,
    pub(super) credentials: NoticeCredentials,
    pub(super) state: Mutex<ApprovalNoticeState>,
    pub(super) book: NoticeBook,
    pub(super) wake: Option<Arc<dyn ApprovalNoticeWakePort>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) pauses: Option<Arc<dyn NoticeDeliveryPauses>>,
}

impl crate::external_provider_supervisor::HostSupervisor {
    pub(crate) fn approval_notice_delivery_port(
        self: &Arc<Self>,
        credentials: NoticeCredentials,
        book: NoticeBook,
        wake: Option<Arc<dyn ApprovalNoticeWakePort>>,
    ) -> Arc<dyn ManagedApprovalNoticePort> {
        Arc::new(ApprovalNoticeAdapter(Arc::new(NoticeDelivery {
            supervisor: self.clone(),
            credentials,
            book,
            state: Mutex::default(),
            wake,
            #[cfg(any(test, feature = "test-support"))]
            pauses: None,
        })))
    }
}

/// One attempt's result: Central's answer, or the run was replaced and the notice goes to
/// the session's current run instead.
enum RunDelivery {
    Answered(ApprovalNoticeDelivery),
    RunReplaced,
}

#[cfg(any(test, feature = "test-support"))]
impl crate::external_provider_supervisor::HostSupervisor {
    /// The notice port a Host composes, reading `credentials.sqlite` through `credentials`
    /// once it is installed: for the joined suites, which start the message system first.
    pub fn approval_notice_delivery_port_for_test(
        self: &Arc<Self>,
        credentials: Arc<
            std::sync::OnceLock<
                Arc<tokio::sync::Mutex<switchboard_credentials_store::CredentialsStore>>,
            >,
        >,
    ) -> Arc<dyn ApprovalNoticeDeliveryPort> {
        self.approval_notice_delivery_port(credentials, NoticeBook::default(), None)
    }

    /// The same port, passing through `pauses` at each of their points: for the cases that
    /// replace the parent's run, or offer a notice again, exactly there.
    pub fn approval_notice_delivery_port_with_pauses_for_test(
        self: &Arc<Self>,
        credentials: Arc<
            std::sync::OnceLock<
                Arc<tokio::sync::Mutex<switchboard_credentials_store::CredentialsStore>>,
            >,
        >,
        pauses: Arc<dyn NoticeDeliveryPauses>,
    ) -> Arc<dyn ApprovalNoticeDeliveryPort> {
        self.approval_notice_delivery_port_with_wake_and_pauses(
            credentials,
            NoticeBook::default(),
            None,
            Some(pauses),
        )
    }

    /// The session-proof owner the Host gives the approval, wake and schedule units.
    pub fn session_proof_for_test(&self) -> switchboard_session_registration::WakeSessionProof {
        self.wake_session_proof()
    }

    /// Startup's registration reconciliation, after which registered sessions' proofs are
    /// readable, as `start_message_services` runs it.
    pub async fn start_central_registration_reconciliation_for_test(
        &self,
        status: watch::Receiver<switchboard_message_system::MessageSystemObservation>,
    ) {
        self.start_central_registration_reconciliation(status).await;
    }
}

/// The run `snapshot` shows live, if any.
fn live_run(snapshot: &SessionSnapshot) -> Option<ParentRun> {
    let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
        return None;
    };
    Some(ParentRun {
        owner: snapshot.owner,
        generation,
    })
}

/// Where the parent's run stands for one notice.
enum RunState {
    Idle,
    Busy,
    Gone,
}

fn run_state(snapshot: &SessionSnapshot, run: ParentRun) -> RunState {
    if snapshot.owner != run.owner
        || snapshot.lifecycle
            != (SessionLifecycle::Live {
                generation: run.generation,
            })
    {
        return RunState::Gone;
    }
    // Idle exactly when the owner would admit an idle-only prompt: no turn, nothing queued or
    // in flight, and no setting change under way. A setting's end changes the snapshot even
    // when nothing else does, so a watcher waiting on it wakes.
    match snapshot.turn {
        SessionTurn::Idle
            if !notice_waits_for_session(snapshot)
                && !snapshot.setting_in_progress
                && snapshot.queue.is_empty() =>
        {
            RunState::Idle
        }
        SessionTurn::Idle | SessionTurn::Running { .. } | SessionTurn::Cancelling { .. } => {
            RunState::Busy
        }
    }
}

impl ApprovalNoticeDeliveryPort for ApprovalNoticeAdapter {
    fn deliver_notice(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, ApprovalNoticeDelivery> {
        let adapter = self.clone();
        Box::pin(async move { adapter.deliver(session, request_id).await })
    }
}

impl ApprovalNoticeAdapter {
    async fn deliver(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> ApprovalNoticeDelivery {
        let target = match self.local_session(&session).await {
            Ok(Some(target)) => target,
            Ok(None) => return ApprovalNoticeDelivery::NotHere,
            Err(()) => return ApprovalNoticeDelivery::Failed,
        };
        let mut submission = match self
            .0
            .book
            .claim(&session, &request_id, self.0.supervisor.clock().as_ref())
            .await
        {
            Ok(submission) => submission,
            Err(answer) => return answer,
        };
        for _ in 0..RUN_RESOLUTION_ATTEMPTS {
            match self
                .deliver_to_current_run(&session, &target, &request_id, &mut submission)
                .await
            {
                RunDelivery::Answered(delivery) => return submission.finish(delivery),
                RunDelivery::RunReplaced => {}
            }
        }
        submission.finish(ApprovalNoticeDelivery::Failed)
    }

    /// One delivery attempt on the run the session's owner shows now.
    async fn deliver_to_current_run(
        &self,
        session: &CentralSessionId,
        target: &SessionRef,
        request_id: &ApprovalRequestId,
        submission: &mut crate::approval_notice_book::Submission,
    ) -> RunDelivery {
        let Some(owner) = self
            .0
            .supervisor
            .session_door(target)
            .and_then(|door| door.existing(target))
        else {
            return RunDelivery::Answered(ApprovalNoticeDelivery::NotHere);
        };
        let snapshots = owner.snapshots();
        let snapshot = snapshots.borrow().clone();
        let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
            return RunDelivery::Answered(ApprovalNoticeDelivery::NotHere);
        };
        let run = ParentRun {
            owner: snapshot.owner,
            generation,
        };
        if self.state().busy.holds(session, run, request_id) {
            return RunDelivery::Answered(ApprovalNoticeDelivery::Kept);
        }
        if matches!(run_state(&snapshot, run), RunState::Idle) {
            let prompt = single_notice_prompt(request_id);
            submission.submitting();
            match self.submit(target, run, prompt).await.settlement {
                DrainSettlement::Accepted => {
                    return RunDelivery::Answered(ApprovalNoticeDelivery::Received);
                }
                DrainSettlement::Terminal => {
                    return RunDelivery::Answered(ApprovalNoticeDelivery::NotHere);
                }
                DrainSettlement::Uncertain => {
                    return RunDelivery::Answered(ApprovalNoticeDelivery::NotKnown);
                }
                DrainSettlement::Definite => {
                    return RunDelivery::Answered(ApprovalNoticeDelivery::Failed);
                }
                // The run turned busy first, or was replaced while the prompt was out.
                DrainSettlement::BusyRace => submission.prevented(),
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(pauses) = &self.0.pauses {
            pauses.before_retain(request_id).await;
        }
        RunDelivery::Answered(
            match self.retain_for_run(session, target, run, request_id, snapshots) {
                Retained::StartedQueue | Retained::Joined => ApprovalNoticeDelivery::Kept,
                Retained::Stale => return RunDelivery::RunReplaced,
            },
        )
    }

    /// Keeps `request_id` for `run` only while `run` is the session's live run and no later
    /// run owns its queue; the first notice of a run's queue starts that run's watcher. A run
    /// replaced since the notice resolved it answers `Stale`, and the notice resolves the
    /// session's current run again.
    ///
    /// The owner can still replace `run` between this check and the keep, since its snapshot
    /// does not share the queue lock. Then the run's watcher finds it gone and drops its
    /// queue; Central still holds the request and offers it again while it is unread.
    fn retain_for_run(
        &self,
        session: &CentralSessionId,
        target: &SessionRef,
        run: ParentRun,
        request_id: &ApprovalRequestId,
        snapshots: watch::Receiver<SessionSnapshot>,
    ) -> Retained {
        let retained = {
            let mut state = self.state();
            if self.current_run(target) != Some(run) {
                return Retained::Stale;
            }
            state.busy.retain(session, run, request_id.clone())
        };
        if retained == Retained::StartedQueue {
            self.spawn_drain_when_idle(session.clone(), target.clone(), run, snapshots);
        }
        retained
    }

    /// The live run of the owner the session has now, if any.
    fn current_run(&self, target: &SessionRef) -> Option<ParentRun> {
        self.live_owner_run(target).map(|(run, _)| run)
    }

    /// The live run and snapshot receiver of the owner the session has now, if any.
    pub(super) fn live_owner_run(
        &self,
        target: &SessionRef,
    ) -> Option<(ParentRun, watch::Receiver<SessionSnapshot>)> {
        let owner = self
            .0
            .supervisor
            .session_door(target)
            .and_then(|door| door.existing(target))?;
        let snapshots = owner.snapshots();
        let run = live_run(&snapshots.borrow())?;
        Some((run, snapshots))
    }

    pub(super) fn state(&self) -> std::sync::MutexGuard<'_, ApprovalNoticeState> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The local session `session` names in `credentials.sqlite`, or `None` when it names no
    /// session of this Mac. `Err` when the store cannot answer now.
    pub(super) async fn local_session(
        &self,
        session: &CentralSessionId,
    ) -> Result<Option<SessionRef>, ()> {
        let store = self.0.credentials.get().ok_or(())?;
        let credential = store
            .lock()
            .await
            .lookup_session_credential_by_central_id(session)
            .await
            .map_err(|_| ())?;
        let Some(credential) = credential else {
            return Ok(None);
        };
        serde_json::from_value(serde_json::json!({
            "endpoint": {
                "serviceId": credential.endpoint_service_id,
                "endpointId": credential.endpoint_id,
            },
            "sessionId": credential.agent_session_id,
        }))
        .map(Some)
        .map_err(|_| ())
    }

    /// One id-only prompt on exactly `run`, and how it ended.
    async fn submit(&self, target: &SessionRef, run: ParentRun, text: String) -> SubmissionEnding {
        self.0
            .supervisor
            .submit_observed_notice(target, run, NoticePlacement::Direct, text)
            .await
    }
}

impl crate::external_provider_supervisor::HostSupervisor {
    pub(crate) async fn write_exhaustion_notice(
        &self,
        target: &SessionRef,
        text: String,
    ) -> ApprovalNoticeDelivery {
        let Some(owner) = self
            .session_door(target)
            .and_then(|door| door.existing(target))
        else {
            return ApprovalNoticeDelivery::NotHere;
        };
        let Some(run) = live_run(&owner.snapshots().borrow()) else {
            return ApprovalNoticeDelivery::NotHere;
        };
        if self
            .submit_observed_notice(target, run, NoticePlacement::Direct, text)
            .await
            .settlement
            == DrainSettlement::Accepted
        {
            ApprovalNoticeDelivery::Received
        } else {
            ApprovalNoticeDelivery::Failed
        }
    }
    /// One plain message placed on exactly `run`, and how it ended.
    pub(super) async fn submit_text_on_observed_run(
        &self,
        target: &SessionRef,
        run: ParentRun,
        placement: NoticePlacement,
        text: String,
    ) -> SubmissionEnding {
        self.submit_observed_notice(target, run, placement, text)
            .await
    }

    async fn submit_observed_notice(
        &self,
        target: &SessionRef,
        run: ParentRun,
        placement: NoticePlacement,
        text: String,
    ) -> SubmissionEnding {
        let definite = SubmissionEnding::before_submission(DrainSettlement::Definite);
        let supervisor = self;
        let Ok(Some(record)) = supervisor
            .schedule_store()
            .lock()
            .await
            .session_record(target)
            .await
        else {
            return definite;
        };
        let Ok(content) = session_event_model::PromptContent::text(text) else {
            return definite;
        };
        let attempt = String::from(NoticeAttemptId::mint(supervisor.clock().utc_now()));
        let (Ok(operation_id), Ok(input_id)) = (
            OperationId::try_from(attempt.clone()),
            session_event_model::InputId::new(attempt),
        ) else {
            return definite;
        };
        let submission = ProviderPromptContentsRequest {
            operation_id,
            input_id,
            target: target.clone(),
            requested_by: record.created_by,
            approver: record.approver,
            input: session_event_model::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![content]),
            ),
            busy: PromptBusyPolicy::RefuseBusy,
        };
        let notice_run = NoticeRun {
            owner: run.owner,
            generation: run.generation,
            placement,
        };
        let accepted = supervisor
            .submit_approval_notice_on_observed_run(submission, notice_run)
            .await;
        submission_ending(accepted.as_ref())
    }
}

const READ_AND_ANSWER: &str = "Read each with approval_read, then answer with approval_decide \
     or pass it up with approval_pass_on.";

/// The idle prompt for one notice: its id and the tools, nothing from the offer.
pub(crate) fn single_notice_prompt(request_id: &ApprovalRequestId) -> String {
    format!(
        "This may be a repeat. An approval request routed to this session is waiting for your decision. \
         {request_id}. {READ_AND_ANSWER}"
    )
}

/// The drain prompt for one busy batch: its ids, and how to find every waiting request.
pub(crate) fn batched_notice_prompt(batch: &NoticeBatch<ApprovalRequestId>) -> String {
    let ids = batch
        .ids()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let more = if batch.overflowed() {
        " More arrived than are listed here."
    } else {
        ""
    };
    format!(
        "This may be a repeat. Approval requests routed to this session are waiting for your decision. {ids}.{more} \
         List every waiting request with approval_list, following Page.next until it is null. \
         {READ_AND_ANSWER}"
    )
}

#[cfg(test)]
#[path = "provider_approval_notice_delivery_test.rs"]
mod tests;
