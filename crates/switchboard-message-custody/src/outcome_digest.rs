//! Coalesces a sender session's settled outbox outcomes into one short entry a minute
//! (messages R13).
//!
//! Custody records each flush report here as it hands the report to its sink. At every minute
//! mark the handover runner takes everything waiting and offers each sender session one entry
//! (`outcome_summary`).
//!
//! The digest lives in memory only. Each write's durable answer stays in the outbox store,
//! where the sender reads it with its status call; a restart loses only the pushed summary.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use central_link_protocol::ReplyPayload;
use switchboard_machine_core_store::{OutboxCentralRefusal, OutboxWriteTarget};
use workspace_ids::SessionRef;
use workspace_model::{
    Caller, RefusalReason, WorkspaceReply, WorkspaceResult, central_mail::CentralMailResult,
};

use crate::custody_link::outbox_driver::FlushReport;
pub use crate::outcome_summary::{WriteOutcomeEntry, WriteOutcomeSummary};

/// Every sender session's outcomes waiting for the next minute mark.
#[derive(Debug, Default)]
pub struct OutcomeDigest {
    waiting: BTreeMap<SessionRef, WriteOutcomeSummary>,
}

impl OutcomeDigest {
    /// Records each settled outcome in `report` for its sender session. A person caller has no
    /// session to tell. An answer that does not settle the write is not an outcome.
    pub fn record_flush_report(&mut self, report: &FlushReport) {
        for answer in &report.answered {
            if !answer.notify_sender {
                if let Some(SettledAnswer::Refused(reason)) = settled_answer(&answer.reply) {
                    tracing::warn!(
                        helper = %caller_label(&answer.caller),
                        parent = %target_label(answer.target.as_ref()),
                        request_id = %answer.request,
                        ?reason,
                        "router-authored outbox message refused"
                    );
                }
                continue;
            }
            let Some(summary) = self.summary_for(&answer.caller) else {
                continue;
            };
            match settled_answer(&answer.reply) {
                Some(SettledAnswer::Accepted) => summary.record_accepted(answer.request.clone()),
                Some(SettledAnswer::Refused(reason)) => {
                    summary.record(WriteOutcomeEntry::Refused {
                        request_id: answer.request.clone(),
                        reason,
                    });
                }
                None => {}
            }
        }
        for ended in &report.ended {
            if !ended.notify_sender {
                tracing::warn!(
                    helper = %caller_label(&ended.caller),
                    parent = %target_label(Some(&ended.target)),
                    request_id = %ended.request_id,
                    reason = ?ended.reason,
                    "router-authored outbox message ended without delivery"
                );
                continue;
            }
            if let Some(summary) = self.summary_for(&ended.caller) {
                summary.record(WriteOutcomeEntry::Ended {
                    request_id: ended.request_id.clone(),
                    reason: ended.reason,
                });
            }
        }
        for applied in &report.sender_notices {
            if !applied.notify_sender {
                tracing::warn!(
                    helper = %caller_label(&applied.caller),
                    request_id = %applied.notice.request_id,
                    outcome = ?applied.notice.outcome,
                    "router-authored outbox message delivery notice"
                );
                continue;
            }
            if let Some(summary) = self.summary_for(&applied.caller) {
                use crate::outcome_summary::DeliveryExplanation;
                let explanation = match applied.notice.outcome {
                    workspace_model::central_mail::MessageOutcome::DeliveredSeenNotConfirmed {
                        ..
                    } => DeliveryExplanation::Pending(applied.notice.message_id.clone()),
                    workspace_model::central_mail::MessageOutcome::Refused { .. }
                    | workspace_model::central_mail::MessageOutcome::DeliveryNotConfirmed => {
                        DeliveryExplanation::Checked(None)
                    }
                };
                summary.record(WriteOutcomeEntry::DeliveryNotice {
                    explanation,
                    request_id: applied.notice.request_id.clone(),
                    outcome: applied.notice.outcome,
                });
            }
        }
    }

    /// Takes every waiting summary, sessions in a stable order.
    pub fn take_all(&mut self) -> BTreeMap<SessionRef, WriteOutcomeSummary> {
        let mut taken = std::mem::take(&mut self.waiting);
        taken.retain(|_, summary| !summary.is_empty());
        taken
    }

    /// Returns a summary that was not written, merged with anything recorded since, for the
    /// next minute mark.
    pub fn requeue(&mut self, target: SessionRef, summary: WriteOutcomeSummary) {
        if summary.is_empty() {
            return;
        }
        self.waiting.entry(target).or_default().merge(summary);
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    fn summary_for(&mut self, caller: &Caller) -> Option<&mut WriteOutcomeSummary> {
        match caller {
            Caller::Session(session) => Some(self.waiting.entry(session.clone()).or_default()),
            Caller::Person { .. } => None,
        }
    }
}

/// The digest custody records into and the handover runner takes from. Its lock is never held
/// across an await.
#[derive(Clone, Debug, Default)]
pub struct SharedOutcomeDigest(Arc<Mutex<OutcomeDigest>>);

impl SharedOutcomeDigest {
    /// The digest, even after a panic elsewhere left the lock poisoned: every operation leaves
    /// the map whole.
    pub fn lock(&self) -> MutexGuard<'_, OutcomeDigest> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

enum SettledAnswer {
    Accepted,
    Refused(OutboxCentralRefusal),
}

fn settled_answer(reply: &ReplyPayload) -> Option<SettledAnswer> {
    match reply {
        ReplyPayload::Workspace(WorkspaceReply { result, .. }) => match result {
            WorkspaceResult::Done(_) => Some(SettledAnswer::Accepted),
            WorkspaceResult::Refused(reason) => Some(SettledAnswer::Refused(
                OutboxCentralRefusal::Workspace(reason.clone()),
            )),
            WorkspaceResult::NotFound { item, .. } => Some(SettledAnswer::Refused(
                OutboxCentralRefusal::Workspace(RefusalReason::NotFound { item: item.clone() }),
            )),
            WorkspaceResult::Conflict
            | WorkspaceResult::OutcomeUnknown
            | WorkspaceResult::CentralUnavailable => None,
        },
        ReplyPayload::Mail(result) => match result {
            CentralMailResult::Done(_) => Some(SettledAnswer::Accepted),
            CentralMailResult::Refused(reason) => Some(SettledAnswer::Refused(
                OutboxCentralRefusal::Mail(reason.clone()),
            )),
            CentralMailResult::Conflict
            | CentralMailResult::OutcomeUnknown
            | CentralMailResult::CentralUnavailable => None,
        },
    }
}

fn caller_label(caller: &Caller) -> String {
    match caller {
        Caller::Session(session) => {
            format!("{}/{}", session.machine_id, session.session_id.as_str())
        }
        Caller::Person {
            machine_id,
            person_id,
        } => format!("{machine_id}/person:{person_id}"),
    }
}

fn target_label(target: Option<&OutboxWriteTarget>) -> String {
    match target {
        Some(OutboxWriteTarget::Session { to }) => {
            format!("{}/{}", to.machine_id, to.session_id.as_str())
        }
        Some(OutboxWriteTarget::Thread { thread_id, .. }) => format!("thread:{thread_id}"),
        None => "unknown".to_owned(),
    }
}

#[cfg(test)]
#[path = "outcome_digest_test.rs"]
mod tests;
