//! Retry bearer protection and claim approved interactive sessions independently.
//! A queued row identifies work to check. Only Central can authorize registration.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use chrono::{DateTime, Utc};
use router_clock::{ClockInstant, RuntimeClock};
use switchboard_message_system::{
    MessageSystemObservation, MessageSystemStatus, SessionAdmissionApprovedPort,
    pending_session_admission_store::PendingSessionAdmissionRow,
};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use workspace_ids::SessionApprovalId;

use crate::{
    AdmissionSelection, InteractiveAdmissionFailure as Failure, InteractiveAdmissionInput,
    InteractiveAdmissionOutcome, InteractiveAdmissionRefusal as Refusal, InteractiveHarness,
    InteractiveSessionAdmissionService, ResolvedWorkspace, SessionApprovalStanding as Standing,
    SessionApprovalSummary, WorkspaceSelectionError as Selection, WorkspaceSource,
    machine_workspace_read::link_error, pending_admission_queue::PendingAdmissionQueue,
};

const FIRST_RELOAD: Duration = Duration::from_secs(2);
const FIRST_POLL: Duration = Duration::from_secs(3);
const MAX_DELAY: Duration = Duration::from_secs(30);
const MAX_PUSHED_APPROVALS: usize = 256;

#[cfg(test)]
#[path = "pending_admission_claimer_test.rs"]
mod tests;

/// In-memory hints shared by the message lane and the local admission reconciler.
/// SQLite and Central remain the owners of pending work and approval.
#[derive(Default)]
pub struct SessionAdmissionPushWake {
    approvals: Mutex<BTreeSet<SessionApprovalId>>,
    changed: Notify,
}

impl SessionAdmissionPushWake {
    async fn take_notified_approvals(&self) -> BTreeSet<SessionApprovalId> {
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
        // The durable poller still checks any hint dropped during a burst.
        if approvals.len() < MAX_PUSHED_APPROVALS && approvals.insert(approval_id) {
            drop(approvals);
            self.changed.notify_one();
        }
    }
}

fn poll_delay(created: DateTime<Utc>, now: DateTime<Utc>) -> Duration {
    match (now - created).num_seconds() {
        ..120 => FIRST_POLL,
        120..600 => Duration::from_secs(10),
        _ => MAX_DELAY,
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
        let Some(harness) = InteractiveHarness::from_stored(row.harness) else {
            return Ok(ClaimDisposition::Remove);
        };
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

#[derive(Default)]
struct ClaimSchedule {
    due: BTreeMap<Uuid, ClockInstant>,
}

impl ClaimSchedule {
    async fn sweep(
        &mut self,
        queue: &PendingAdmissionQueue,
        admission: &InteractiveSessionAdmissionService,
        clock: &dyn RuntimeClock,
        immediate_reconnect: bool,
        immediate_approvals: BTreeSet<SessionApprovalId>,
    ) -> Result<Option<ClockInstant>, ()> {
        let rows = queue.unexpired(clock.utc_now()).await?;
        let mut next = BTreeMap::new();
        for row in rows {
            let id = row.pending_admission_id;
            if !immediate_approvals.contains(&row.approval_id) {
                if let Some(&deadline) = self.due.get(&id) {
                    if deadline > clock.monotonic_now() {
                        next.insert(id, deadline);
                        continue;
                    }
                } else if !immediate_reconnect {
                    // Another card's poll or push can bring this sweep forward.
                    // Central already reported Pending when this card was raised.
                    let age = (clock.utc_now() - row.created_at)
                        .to_std()
                        .unwrap_or_default();
                    if age < FIRST_POLL {
                        next.insert(id, clock.monotonic_now().after(FIRST_POLL - age));
                        continue;
                    }
                }
            }
            let retry = match admission.claim_pending_admission(&row).await {
                Ok(ClaimDisposition::Retry) => true,
                Ok(ClaimDisposition::Remove) => false,
                Err(error) => is_transient_claim_failure(&error),
            };
            if retry {
                let now = clock.utc_now();
                let delay = poll_delay(row.created_at, now)
                    .min((row.expires_at - now).to_std().unwrap_or_default());
                next.insert(id, clock.monotonic_now().after(delay));
            } else {
                queue.remove(&row.approval_id).await?;
            }
        }
        self.due = next;
        Ok(self.due.values().copied().min())
    }
}

/// Run as a Host-owned task. A disconnected link pauses claims, but local bearer
/// protection can recover even while the link is down.
pub async fn run_interactive_admission_reconciler(
    mut status: watch::Receiver<MessageSystemObservation>,
    admission: Arc<InteractiveSessionAdmissionService>,
    push_wake: Option<Arc<SessionAdmissionPushWake>>,
    clock: Arc<dyn RuntimeClock>,
    shutdown: CancellationToken,
) -> std::io::Result<()> {
    tokio::select! {
        biased;
        () = shutdown.cancelled() => {}
        () = admission.retired.cancelled() => {}
        () = reconcile(&mut status, &admission, push_wake.as_deref(), clock.as_ref()) => {
            // The Host owns task lifetime even after the status publisher retires.
            shutdown.cancelled().await;
        }
    }
    Ok(())
}

async fn reconcile(
    status: &mut watch::Receiver<MessageSystemObservation>,
    admission: &InteractiveSessionAdmissionService,
    push_wake: Option<&SessionAdmissionPushWake>,
    clock: &dyn RuntimeClock,
) {
    let Some(credentials) = admission.credentials.get() else {
        return;
    };
    let mut connected = false;
    let mut schedule = ClaimSchedule::default();
    let mut immediate_approvals = BTreeSet::new();
    let mut claim_due = None;
    let mut reload_delay = FIRST_RELOAD;
    let mut reload_due =
        (!admission.proofs_open()).then(|| clock.monotonic_now().after(reload_delay));
    loop {
        let online = status.borrow_and_update().status == MessageSystemStatus::Connected;
        let reconnect = online && !connected;
        connected = online;
        if reconnect {
            schedule.due.clear();
            claim_due = Some(clock.monotonic_now());
            reload_delay = FIRST_RELOAD;
        } else if !online {
            claim_due = None;
        }
        // Re-adopt files on every connection, including when the startup reload
        // marked all credentials but could not yet see an active enrollment.
        if reconnect
            || (!admission.proofs_open()
                && reload_due.is_some_and(|at| at <= clock.monotonic_now()))
        {
            if admission.reload_bearers().await.is_err() {
                tracing::warn!("interactive session bearer reload failed");
            }
            if !admission.proofs_open() {
                if !reconnect {
                    reload_delay = (reload_delay * 2).min(MAX_DELAY);
                }
                reload_due = Some(clock.monotonic_now().after(reload_delay));
            }
        }
        if admission.proofs_open() {
            reload_due = None;
        }
        if claim_due.is_some_and(|at| at <= clock.monotonic_now()) {
            // A hint is used once, even if its approval no longer has a queued row.
            let approvals = std::mem::take(&mut immediate_approvals);
            claim_due = match &admission.pending {
                None => None,
                Some(queue) => schedule
                    .sweep(queue, admission, clock, reconnect, approvals)
                    .await
                    .unwrap_or_else(|()| {
                        tracing::warn!("could not reconcile stored pending session admissions");
                        Some(clock.monotonic_now().after(FIRST_POLL))
                    }),
            };
        }
        let deadline = reload_due.into_iter().chain(claim_due).min();
        tokio::select! {
            () = credentials.reload_wake.notified(), if !admission.proofs_open() => {
                reload_due = Some(clock.monotonic_now());
            }
            changed = status.changed() => if changed.is_err() { return; },
            () = async {
                if let Some(queue) = &admission.pending {
                    queue.changed.notified().await;
                } else {
                    std::future::pending::<()>().await;
                }
            }, if online => {
                let first_due = clock.monotonic_now().after(FIRST_POLL);
                claim_due = Some(claim_due.map_or(first_due, |existing| existing.min(first_due)));
            }
            approvals = async {
                if let Some(push_wake) = push_wake {
                    push_wake.take_notified_approvals().await
                } else {
                    std::future::pending().await
                }
            }, if online => {
                immediate_approvals = approvals;
                claim_due = Some(clock.monotonic_now());
            }
            () = async {
                if let Some(at) = deadline {
                    clock.sleep_until(at).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
}
