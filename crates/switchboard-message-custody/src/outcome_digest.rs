//! Coalesces a sender session's settled outbox outcomes into one short entry a minute
//! (messages R13).
//!
//! Custody records each flush report here as it hands the report to its sink. At every minute
//! mark the handover runner takes everything waiting and offers each sender session one entry:
//! how many of its writes were accepted, and each refusal, ending or delivery outcome with its
//! reason. The entry never carries a message body.
//!
//! The digest lives in memory only. Each write's durable answer stays in the outbox store,
//! where the sender reads it with its status call; a restart loses only the pushed summary.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use central_link_protocol::ReplyPayload;
use switchboard_machine_core_store::{OutboxCancellation, OutboxCentralRefusal};
use workspace_ids::{RequestId, SessionRef};
use workspace_model::{
    Caller, RefusalReason, WorkspaceReply, WorkspaceResult,
    central_mail::{
        CentralMailRefusal, CentralMailResult, MessageOutcome, MessageRefusal, TimingRequirement,
    },
};

use crate::custody_link::outbox_driver::FlushReport;

/// One settled outcome the sender is told about besides its accepted count.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WriteOutcomeEntry {
    /// Central refused the write.
    Refused {
        request_id: RequestId,
        reason: OutboxCentralRefusal,
    },
    /// The write ended in the outbox at its fifteen-minute cutoff (R9).
    Ended {
        request_id: RequestId,
        reason: OutboxCancellation,
    },
    /// Central told the sender how its accepted direct message ended (R10, refusals).
    DeliveryNotice {
        request_id: RequestId,
        outcome: MessageOutcome,
    },
}

/// Which kind of line an entry is; one request has at most one line of each kind.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum EntryKind {
    Refused,
    Ended,
    DeliveryNotice,
}

impl WriteOutcomeEntry {
    #[must_use]
    pub fn request_id(&self) -> &RequestId {
        match self {
            Self::Refused { request_id, .. }
            | Self::Ended { request_id, .. }
            | Self::DeliveryNotice { request_id, .. } => request_id,
        }
    }

    fn key(&self) -> (RequestId, EntryKind) {
        let kind = match self {
            Self::Refused { .. } => EntryKind::Refused,
            Self::Ended { .. } => EntryKind::Ended,
            Self::DeliveryNotice { .. } => EntryKind::DeliveryNotice,
        };
        (self.request_id().clone(), kind)
    }

    fn write_line(&self, text: &mut String) {
        let _ = match self {
            Self::Refused { request_id, reason } => {
                write!(
                    text,
                    "refused {request_id}: {}",
                    central_refusal_words(reason)
                )
            }
            Self::Ended { request_id, reason } => {
                let words = match reason {
                    OutboxCancellation::NotSentWithin15Minutes => "not sent",
                    OutboxCancellation::NotConfirmedWithin15Minutes => {
                        "not confirmed, may have been delivered"
                    }
                };
                write!(text, "ended {request_id}: {words}")
            }
            Self::DeliveryNotice {
                request_id,
                outcome,
            } => {
                let words = match outcome {
                    MessageOutcome::Refused { reason } => {
                        format!("refused ({})", message_refusal_words(*reason))
                    }
                    MessageOutcome::DeliveryNotConfirmed => "not delivered, cancelled".to_owned(),
                    MessageOutcome::DeliveredSeenNotConfirmed { .. } => {
                        "delivered, not confirmed seen".to_owned()
                    }
                };
                write!(text, "delivery {request_id}: {words}")
            }
        };
    }
}

/// What one sender session is told at one minute mark.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WriteOutcomeSummary {
    accepted: BTreeSet<RequestId>,
    entries: BTreeMap<(RequestId, EntryKind), WriteOutcomeEntry>,
}

impl WriteOutcomeSummary {
    /// How many distinct writes Central accepted.
    #[must_use]
    pub fn accepted(&self) -> usize {
        self.accepted.len()
    }

    /// Each refusal, ending and delivery outcome, ordered by request id.
    pub fn entries(&self) -> impl Iterator<Item = &WriteOutcomeEntry> {
        self.entries.values()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.accepted.is_empty() && self.entries.is_empty()
    }

    /// How many outcomes the entry covers.
    #[must_use]
    pub fn count(&self) -> usize {
        self.accepted.len() + self.entries.len()
    }

    pub fn record_accepted(&mut self, request_id: RequestId) {
        self.accepted.insert(request_id);
    }

    /// Keeps one line per request and kind; a repeated report replaces its earlier line.
    pub fn record(&mut self, entry: WriteOutcomeEntry) {
        self.entries.insert(entry.key(), entry);
    }

    /// Folds `other` into this summary without counting a request twice.
    pub fn merge(&mut self, other: Self) {
        self.accepted.extend(other.accepted);
        for (key, entry) in other.entries {
            self.entries.entry(key).or_insert(entry);
        }
    }

    /// The one short entry the session reads: the accepted count, then each other outcome
    /// with its request id and reason.
    #[must_use]
    pub fn format_text(&self) -> String {
        let mut text = format!("Outbox outcomes: {} accepted", self.accepted.len());
        for entry in self.entries.values() {
            text.push_str("; ");
            entry.write_line(&mut text);
        }
        text.push('.');
        text
    }
}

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
            let Some(summary) = self.summary_for(&answer.caller) else {
                continue;
            };
            match settled_answer(&answer.reply) {
                Some(SettledAnswer::Accepted) => summary.record_accepted(answer.request.clone()),
                Some(SettledAnswer::Refused(reason)) => {
                    summary.record(WriteOutcomeEntry::Refused {
                        request_id: answer.request.clone(),
                        reason,
                    })
                }
                None => {}
            }
        }
        for ended in &report.ended {
            if let Some(summary) = self.summary_for(&ended.caller) {
                summary.record(WriteOutcomeEntry::Ended {
                    request_id: ended.request_id.clone(),
                    reason: ended.reason,
                });
            }
        }
        for applied in &report.sender_notices {
            if let Some(summary) = self.summary_for(&applied.caller) {
                summary.record(WriteOutcomeEntry::DeliveryNotice {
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

fn central_refusal_words(reason: &OutboxCentralRefusal) -> String {
    match reason {
        OutboxCentralRefusal::Workspace(reason)
        | OutboxCentralRefusal::Mail(CentralMailRefusal::Workspace(reason)) => reason.to_string(),
        OutboxCentralRefusal::Mail(reason) => mail_refusal_words(reason).to_owned(),
    }
}

fn mail_refusal_words(reason: &CentralMailRefusal) -> &'static str {
    match reason {
        CentralMailRefusal::NotSession => "a session caller is required",
        CentralMailRefusal::TimeOutOfRange { .. } => "the time is out of range",
        CentralMailRefusal::TimingViolation { requirement, .. } => match requirement {
            TimingRequirement::FiveMinuteGrid => "a five-minute mark is required",
            TimingRequirement::WithinSevenDays => "a time within seven days is required",
            TimingRequirement::FutureTime => "a future time is required",
        },
        CentralMailRefusal::Workspace(_) => "the workspace refused it",
        CentralMailRefusal::UnknownSession { .. } => "the recipient session is unknown",
        CentralMailRefusal::RecipientSessionEnded { .. } => "the recipient session has ended",
        CentralMailRefusal::NoOccurrence => "the schedule has no occurrence",
        CentralMailRefusal::InvalidInput { .. } => "invalid input",
        CentralMailRefusal::WakeNotFound { .. } => "the wake was not found",
        CentralMailRefusal::WakeAlreadyFired { .. } => "the wake already fired",
        CentralMailRefusal::AutomationNotFound { .. } => "the automation was not found",
        CentralMailRefusal::AutomationAlreadyDone { .. } => "the automation is already done",
    }
}

fn message_refusal_words(reason: MessageRefusal) -> &'static str {
    match reason {
        MessageRefusal::UnknownSession => "the recipient's Mac does not know the session",
        MessageRefusal::AmbiguousSession => "the recipient session is ambiguous",
        MessageRefusal::CannotSteer => "the recipient was in a turn",
    }
}

#[cfg(test)]
#[path = "outcome_digest_test.rs"]
mod tests;
