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
use switchboard_machine_core_store::{OutboxCancellation, OutboxCentralRefusal, OutboxWriteTarget};
use workspace_ids::{RequestId, SessionRef};
use workspace_model::{
    Caller, RefusalReason, WorkspaceReply, WorkspaceResult,
    central_mail::{CentralMailResult, MessageOutcome},
};

use crate::custody_link::outbox_driver::FlushReport;
pub use crate::outcome_summary::{WriteOutcomeEntry, WriteOutcomeSummary};

/// One silent (`notify_sender = 0`) outbox write that was refused, ended without delivery,
/// or received a Central delivery notice. Returned as data so the logging layer writes the
/// warning line without coupling custody to `tracing`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SilentWriteReport {
    Refused {
        helper: Caller,
        parent: Option<OutboxWriteTarget>,
        request_id: RequestId,
        reason: OutboxCentralRefusal,
    },
    Ended {
        helper: Caller,
        parent: OutboxWriteTarget,
        request_id: RequestId,
        reason: OutboxCancellation,
    },
    DeliveryNotice {
        helper: Caller,
        request_id: RequestId,
        outcome: MessageOutcome,
    },
}

/// Extracts every silent (`notify_sender = 0`) refusal, cutoff ending, or delivery notice
/// from `report` for operator logging.
#[must_use]
pub fn silent_write_reports(report: &FlushReport) -> Vec<SilentWriteReport> {
    let mut reports = Vec::new();
    for answer in &report.answered {
        if !answer.notify_sender
            && let Some(SettledAnswer::Refused(reason)) = settled_answer(&answer.reply)
        {
            reports.push(SilentWriteReport::Refused {
                helper: answer.caller.clone(),
                parent: answer.target.clone(),
                request_id: answer.request.clone(),
                reason,
            });
        }
    }
    for ended in &report.ended {
        if !ended.notify_sender {
            reports.push(SilentWriteReport::Ended {
                helper: ended.caller.clone(),
                parent: ended.target.clone(),
                request_id: ended.request_id.clone(),
                reason: ended.reason,
            });
        }
    }
    for applied in &report.sender_notices {
        if !applied.notify_sender {
            reports.push(SilentWriteReport::DeliveryNotice {
                helper: applied.caller.clone(),
                request_id: applied.notice.request_id.clone(),
                outcome: applied.notice.outcome,
            });
        }
    }
    reports
}

/// Every sender session's outcomes waiting for the next minute mark.
#[derive(Debug, Default)]
pub struct OutcomeDigest {
    waiting: BTreeMap<SessionRef, WriteOutcomeSummary>,
}

impl OutcomeDigest {
    /// Records each settled outcome in `report` for its sender session. A person caller has no
    /// session to tell, and a silent (`notify_sender = 0`) write is skipped. An answer that does
    /// not settle the write is not an outcome.
    pub fn record_flush_report(&mut self, report: &FlushReport) {
        for answer in &report.answered {
            if !answer.notify_sender {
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
                continue;
            }
            if let Some(summary) = self.summary_for(&applied.caller) {
                use crate::outcome_summary::DeliveryExplanation;
                let explanation = match applied.notice.outcome {
                    // The recipient's Mac holds these two, so it can say why it waits.
                    MessageOutcome::DeliveredSeenNotConfirmed { .. }
                    | MessageOutcome::StillWaiting {
                        arrived_at: Some(_),
                        ..
                    } => DeliveryExplanation::Pending(applied.notice.message_id.clone()),
                    MessageOutcome::Refused { .. }
                    | MessageOutcome::DeliveryNotConfirmed
                    | MessageOutcome::StillWaiting {
                        arrived_at: None, ..
                    } => DeliveryExplanation::Checked(None),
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

#[cfg(test)]
#[path = "outcome_digest_test.rs"]
mod tests;
