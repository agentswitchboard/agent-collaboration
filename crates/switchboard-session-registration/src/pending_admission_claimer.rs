//! Retry bearer protection and claim approved interactive sessions independently.
//! A queued row identifies work to check. Only Central can authorize registration.
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use router_clock::{ClockInstant, RuntimeClock};
use switchboard_message_system::{
    SessionAdmissionApprovedPort, pending_session_admission_store::PendingSessionAdmissionRow,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use workspace_ids::SessionApprovalId;

use crate::{
    AdmissionSelection, InteractiveAdmissionFailure as Failure, InteractiveAdmissionInput,
    InteractiveAdmissionOutcome, InteractiveAdmissionRefusal as Refusal, InteractiveHarness,
    InteractiveSessionAdmissionService, ResolvedWorkspace, SessionApprovalStanding as Standing,
    SessionApprovalSummary, WorkspaceSelectionError as Selection, WorkspaceSource,
    machine_workspace_read::link_error, pending_admission_queue::PendingAdmissionQueue,
};

const FIRST_RELOAD: Duration = Duration::from_secs(2);
const MAX_RELOAD_DELAY: Duration = Duration::from_secs(30);
const MAX_PUSHED_APPROVALS: usize = 256;

#[cfg(test)]
#[path = "pending_admission_claimer_test.rs"]
mod tests;

/// In-memory hints shared by the message lane and the local admission reconciler.
/// SQLite and Central remain the owners of pending work and approval.
#[derive(Default)]
pub struct SessionAdmissionPushWake {
    approvals: Mutex<AdmissionHints>,
    changed: Notify,
}

#[derive(Default)]
struct AdmissionHints {
    all: bool,
    ids: BTreeSet<SessionApprovalId>,
}

impl SessionAdmissionPushWake {
    async fn take_notified_approvals(&self) -> AdmissionHints {
        self.changed.notified().await;
        std::mem::take(
            &mut *self
                .approvals
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

impl SessionAdmissionApprovedPort for SessionAdmissionPushWake {
    fn notify_approved(&self, approval_id: SessionApprovalId) {
        let mut approvals = self
            .approvals
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Overflow coalesces to one durable queue walk. Never lose an approval.
        if approvals.ids.len() >= MAX_PUSHED_APPROVALS {
            approvals.all = true;
        } else {
            approvals.ids.insert(approval_id);
        }
        drop(approvals);
        self.changed.notify_one();
    }
}

fn is_transient_claim_failure(error: &Refusal) -> bool {
    match error {
        Refusal::NotReady | Refusal::Retired | Refusal::StoredSessionsUnreadable(_) => true,
        Refusal::BearerFile(error) => error.temporary_io,
        Refusal::Admission(failure) => match failure {
            Failure::CentralUnavailable
            | Failure::KeyUnavailable
            | Failure::Store
            | Failure::CredentialNotSaved
            | Failure::RegisterUncertain(_)
            | Failure::RaiseUncertain => true,
            Failure::Selection(reason) => matches!(
                reason,
                Selection::CentralLinkUnavailable
                    | Selection::NotReached
                    | Selection::AnswerLost
                    | Selection::Stopping
                    | Selection::Storage
            ),
            Failure::ClosedApproval { .. }
            | Failure::ApprovalMismatch
            | Failure::InvalidSessionId
            | Failure::ManagedSession
            | Failure::AdmittedToOtherWorkspace { .. }
            | Failure::AdmittedUnderOtherEndpoint { .. }
            | Failure::RegisteredWithoutLocalCredential
            | Failure::AddressEnded
            | Failure::Refused(_)
            | Failure::ApprovalRefused(_)
            | Failure::CentralRefused
            | Failure::CredentialUnreadable => false,
        },
        Refusal::InvalidSessionId(_)
        | Refusal::InvalidWorkspaceId(_)
        | Refusal::InvalidApprovalId(_)
        | Refusal::HarnessRequired
        | Refusal::UnknownHarness(_) => false,
    }
}

enum ClaimDisposition {
    Retry,
    Remove,
}

impl InteractiveSessionAdmissionService {
    fn proofs_open(&self) -> bool {
        self.credentials
            .get()
            .is_some_and(|credentials| credentials.interactive_proofs_open())
    }

    async fn claim_pending_admission(
        &self,
        row: &PendingSessionAdmissionRow,
    ) -> Result<ClaimDisposition, Refusal> {
        let credentials = self.credentials.get().ok_or(Refusal::NotReady)?;
        let link = credentials
            .calls
            .registered_link()
            .map_err(|error| Failure::Selection(link_error(error.status)))?;
        let enrollment = link.enrollment();
        let harness = InteractiveHarness::from_stored(row.harness);
        let session = self.session_ref(harness, row.agent_session_id.as_str())?;
        if row.machine_id != enrollment.machine_id
            || row.enrollment_id != enrollment.enrollment_id.as_str()
            || row.organization_id != enrollment.organization_id.as_str()
            || row.endpoint_service_id != String::from(session.endpoint.service_id)
            || row.endpoint_id != String::from(session.endpoint.endpoint_id)
        {
            return Ok(ClaimDisposition::Remove);
        }
        let card = credentials
            .read_admission_card(
                &link,
                &row.approval_id,
                &row.agent_session_id,
                harness,
                Some(&row.workspace_id),
            )
            .await?;
        match SessionApprovalSummary::from(&card).standing {
            Standing::Pending => return Ok(ClaimDisposition::Retry),
            Standing::Declined | Standing::Expired | Standing::Withdrawn | Standing::Superseded => {
                return Ok(ClaimDisposition::Remove);
            }
            Standing::Approved | Standing::Used => {}
        }
        // Recheck the card under the same admission lock as the CLI. In particular,
        // Used can only confirm this credential or follow Central's crash-recovery rule.
        let selection = AdmissionSelection::new(
            enrollment,
            ResolvedWorkspace {
                workspace_id: row.workspace_id.clone(),
                workspace_source: WorkspaceSource::Approval,
            },
        );
        let input = InteractiveAdmissionInput {
            session_id: row.agent_session_id.as_str().to_owned(),
            workspace_id: row.workspace_id.as_str().to_owned(),
            harness: Some(harness.as_str().to_owned()),
            approval_id: Some(row.approval_id.as_str().to_owned()),
        };
        match Box::pin(self.admit_inner(input, Some(&selection), Some(row))).await? {
            InteractiveAdmissionOutcome::Admitted(_) => Ok(ClaimDisposition::Remove),
            InteractiveAdmissionOutcome::PendingApproval(_) => Ok(ClaimDisposition::Retry),
        }
    }
}

enum ClaimTrigger {
    Reconnected,
    Queued,
    Pushed(AdmissionHints),
    BoundedRetry,
    Healthy(Vec<Option<SessionApprovalId>>),
    LocalExpiry,
}

#[derive(Default)]
struct ClaimSchedule {
    known: BTreeSet<SessionApprovalId>,
    retry_ids: BTreeSet<SessionApprovalId>,
    retry_all: bool,
    retry_attempt: usize,
    retry_due: Option<ClockInstant>,
    owed: Option<switchboard_message_system::OwedWorkSlot<Option<SessionApprovalId>>>,
}

impl ClaimSchedule {
    fn schedule_retry(
        &mut self,
        clock: &dyn router_clock::ClockNow,
        admission: &InteractiveSessionAdmissionService,
    ) {
        self.retry_due = None;
        if !self.retry_all && self.retry_ids.is_empty() {
            return;
        }
        if let Some(delay) = crate::EVENT_RETRIES.get(self.retry_attempt) {
            self.retry_attempt += 1;
            self.retry_due = Some(clock.monotonic_now().after(*delay));
        } else {
            tracing::warn!("pending admissions still unavailable, waiting for link health");
            if self.owed.is_none() {
                self.owed = admission
                    .credentials
                    .get()
                    .and_then(|credentials| credentials.calls.owed_work_slot());
            }
            if let Some(slot) = &self.owed {
                if std::mem::take(&mut self.retry_all) {
                    slot.after_fast_retries(None, clock.monotonic_now());
                }
                for id in std::mem::take(&mut self.retry_ids) {
                    slot.after_fast_retries(Some(id), clock.monotonic_now());
                }
            }
        }
    }

    async fn sweep(
        &mut self,
        queue: &PendingAdmissionQueue,
        admission: &InteractiveSessionAdmissionService,
        clock: &dyn router_clock::ClockNow,
        trigger: ClaimTrigger,
    ) -> Result<Option<ClockInstant>, ()> {
        let local = matches!(trigger, ClaimTrigger::LocalExpiry);
        if matches!(trigger, ClaimTrigger::Reconnected) {
            self.owed = None;
        }
        let healthy = matches!(trigger, ClaimTrigger::Healthy(_));
        if !local && !healthy && !matches!(trigger, ClaimTrigger::BoundedRetry) {
            self.retry_attempt = 0;
        }
        let Ok(rows) = queue.unexpired(clock.utc_now()).await else {
            match trigger {
                ClaimTrigger::LocalExpiry => return Err(()),
                ClaimTrigger::Reconnected | ClaimTrigger::Queued => self.retry_all = true,
                ClaimTrigger::Pushed(hints) => {
                    self.retry_all |= hints.all;
                    self.retry_ids.extend(hints.ids);
                }
                ClaimTrigger::Healthy(keys) => {
                    if let Some(slot) = &self.owed {
                        for key in keys {
                            slot.after_fast_retries(key, clock.monotonic_now());
                        }
                    }
                    return Err(());
                }
                ClaimTrigger::BoundedRetry => {}
            }
            self.schedule_retry(clock, admission);
            return Err(());
        };
        if let Some(slot) = &self.owed {
            let active: BTreeSet<_> = rows.iter().map(|row| &row.approval_id).collect();
            slot.retain(|key| match key {
                Some(id) => active.contains(id),
                None => !matches!(&trigger, ClaimTrigger::Healthy(keys) if keys.contains(&None)),
            });
        }
        let mut failed = BTreeSet::new();
        let mut next = BTreeSet::new();
        let mut expiry = None;
        for row in rows {
            let retry = self.retry_all || self.retry_ids.contains(&row.approval_id);
            let claim = match &trigger {
                ClaimTrigger::Reconnected => true,
                ClaimTrigger::Queued => retry || !self.known.contains(&row.approval_id),
                ClaimTrigger::Pushed(hints) => {
                    retry || hints.all || hints.ids.contains(&row.approval_id)
                }
                ClaimTrigger::BoundedRetry => retry,
                ClaimTrigger::Healthy(keys) => {
                    keys.contains(&None) || keys.contains(&Some(row.approval_id.clone()))
                }
                ClaimTrigger::LocalExpiry => false,
            };
            if claim {
                let result = admission.claim_pending_admission(&row).await;
                if let Some(slot) = &self.owed {
                    let key = Some(row.approval_id.clone());
                    if healthy && result.as_ref().is_err_and(is_transient_claim_failure) {
                        slot.after_fast_retries(key, clock.monotonic_now());
                    } else {
                        slot.clear_owed(&key);
                    }
                }
                match result {
                    Ok(ClaimDisposition::Retry) => {}
                    Err(error) if is_transient_claim_failure(&error) => {
                        if !healthy {
                            failed.insert(row.approval_id.clone());
                        }
                    }
                    Ok(ClaimDisposition::Remove) | Err(_) => {
                        if queue.remove(&row.approval_id).await.is_ok() {
                            continue;
                        }
                        tracing::warn!("could not remove settled pending admission");
                    }
                }
            } else if retry {
                failed.insert(row.approval_id.clone());
            }
            if claim || self.known.contains(&row.approval_id) {
                next.insert(row.approval_id);
            }
            let at = clock.monotonic_now().after(
                (row.expires_at - clock.utc_now())
                    .to_std()
                    .unwrap_or_default(),
            );
            expiry = Some(expiry.map_or(at, |prior: ClockInstant| prior.min(at)));
        }
        self.known = next;
        self.retry_ids = failed;
        if !local && !healthy {
            self.retry_all = false;
            self.schedule_retry(clock, admission);
        } else if self.retry_ids.is_empty() && !self.retry_all {
            self.retry_due = None;
        }
        Ok(expiry)
    }
}

/// Run as a Host-owned task. Local custody and expiry remain live while offline.
pub async fn run_interactive_admission_reconciler(
    admission: Arc<InteractiveSessionAdmissionService>,
    push_wake: Option<Arc<SessionAdmissionPushWake>>,
    clock: Arc<dyn RuntimeClock>,
    shutdown: CancellationToken,
) -> std::io::Result<()> {
    tokio::select! {
        biased;
        () = shutdown.cancelled() => {}
        () = admission.retired.cancelled() => {}
        () = reconcile(&admission, push_wake.as_deref(), clock.as_ref()) => {}
    }
    Ok(())
}

async fn local_deadline(clock: &dyn RuntimeClock, deadline: Option<ClockInstant>) {
    match deadline {
        Some(at) => clock.sleep_until(at).await,
        None => std::future::pending().await,
    }
}

async fn reconcile(
    admission: &InteractiveSessionAdmissionService,
    push_wake: Option<&SessionAdmissionPushWake>,
    clock: &dyn RuntimeClock,
) {
    let Some(credentials) = admission.credentials.get() else {
        return;
    };
    let mut registrations = credentials.calls.subscribe_registered_link();
    let mut schedule = ClaimSchedule::default();
    let mut expiry = Some(clock.monotonic_now());
    let mut reload_delay = FIRST_RELOAD;
    let mut reload_due =
        (!admission.proofs_open()).then(|| clock.monotonic_now().after(reload_delay));
    loop {
        let trigger = tokio::select! {
            biased;
            permit = registrations.next_reconnect() => {
                if permit.is_none() {return;}
                reload_delay = FIRST_RELOAD;
                ClaimTrigger::Reconnected
            }
            () = credentials.reload_wake.notified(), if !admission.proofs_open() => {
                reload_due = Some(clock.monotonic_now());
                continue;
            }
            () = local_deadline(clock, reload_due) => {
                if admission.reload_bearers().await.is_err() {
                    tracing::warn!("interactive session bearer reload failed");
                }
                reload_delay = (reload_delay * 2).min(MAX_RELOAD_DELAY);
                reload_due = (!admission.proofs_open()).then(||clock.monotonic_now().after(reload_delay));
                continue;
            }
            () = async {
                if let Some(queue) = &admission.pending {queue.changed.notified().await;}
                else {std::future::pending::<()>().await;}
            } => ClaimTrigger::Queued,
            approvals = async {
                if let Some(wake) = push_wake {wake.take_notified_approvals().await}
                else {std::future::pending().await}
            } => ClaimTrigger::Pushed(approvals),
            due = switchboard_message_system::OwedWorkSlot::wait_if_present(schedule.owed.as_ref()) => ClaimTrigger::Healthy(due),
            () = local_deadline(clock, schedule.retry_due) => ClaimTrigger::BoundedRetry,
            () = local_deadline(clock,expiry) => ClaimTrigger::LocalExpiry,
        };
        if matches!(trigger, ClaimTrigger::Reconnected) {
            if admission.reload_bearers().await.is_err() {
                tracing::warn!("interactive session bearer reload failed");
            }
            reload_due =
                (!admission.proofs_open()).then(|| clock.monotonic_now().after(reload_delay));
        }
        expiry = if let Some(queue) = &admission.pending {
            let trigger = if credentials.calls.registered_link().is_ok() {
                trigger
            } else {
                schedule.retry_due = None;
                ClaimTrigger::LocalExpiry
            };
            schedule
                .sweep(queue, admission, clock, trigger)
                .await
                .unwrap_or_else(|()| {
                    tracing::warn!("could not reconcile stored pending session admissions");
                    Some(clock.monotonic_now().after(MAX_RELOAD_DELAY))
                })
        } else {
            None
        };
    }
}
