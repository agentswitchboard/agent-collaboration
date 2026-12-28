//! The one short entry a sender session reads about its own writes (messages R13): how many
//! were accepted, and each refusal, ending or delivery outcome with its reason. The entry never
//! carries a message body.
//!
//! This module only names and words outcomes. Recording them from custody's flush reports is
//! `outcome_digest`'s job, so the notice that carries an entry does not depend on custody.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use switchboard_machine_core_store::{OutboxCancellation, OutboxCentralRefusal};
use workspace_ids::{MessageId, RequestId};
use workspace_model::{
    Timestamp,
    central_mail::{CentralMailRefusal, MessageOutcome, MessageRefusal, TimingRequirement},
    message_wait::MessageWaitReason,
};

/// Why a message was not shown, and when its delivery window ends, as Central
/// stored them together.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CheckedWait {
    pub reason: MessageWaitReason,
    pub cutoff: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeliveryExplanation {
    Pending(MessageId),
    Checked(Option<CheckedWait>),
}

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
    /// Central told the sender that its accepted direct message still waits, or how it
    /// ended (R10, refusals).
    DeliveryNotice {
        request_id: RequestId,
        outcome: MessageOutcome,
        explanation: DeliveryExplanation,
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
                explanation,
            } => {
                let words = delivery_words(outcome, explanation);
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

    pub(crate) fn pending_explanations(
        &mut self,
    ) -> impl Iterator<Item = &mut DeliveryExplanation> {
        self.entries.values_mut().filter_map(|entry| match entry {
            WriteOutcomeEntry::DeliveryNotice {
                explanation: pending @ DeliveryExplanation::Pending(_),
                ..
            } => Some(pending),
            _ => None,
        })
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

/// Times come from the message itself, so a message with a shorter stored window
/// is never described with another one's length.
fn delivery_words(outcome: &MessageOutcome, explanation: &DeliveryExplanation) -> String {
    let checked = match explanation {
        DeliveryExplanation::Checked(checked) => checked.as_ref(),
        DeliveryExplanation::Pending(_) => None,
    };
    match outcome {
        MessageOutcome::Refused { reason } => {
            format!("refused ({})", message_refusal_words(*reason))
        }
        MessageOutcome::DeliveryNotConfirmed => "not delivered, cancelled".to_owned(),
        MessageOutcome::DeliveredSeenNotConfirmed { .. } => checked.map_or_else(
            || "delivered, not confirmed seen".to_owned(),
            |wait| {
                format!(
                    "delivered, not shown by {}: {}; still readable in its inbox",
                    delivery_time(wait.cutoff),
                    wait.reason.explanation()
                )
            },
        ),
        MessageOutcome::StillWaiting { arrived_at, cutoff } => {
            let reason = match (arrived_at, checked) {
                (None, _) => "its Mac is away",
                (Some(_), Some(wait)) => wait.reason.explanation(),
                (Some(_), None) => "delivered, not confirmed seen",
            };
            format!(
                "still waiting (trying until {}); {reason}",
                delivery_time(*cutoff)
            )
        }
    }
}

fn delivery_time(time: Timestamp) -> impl std::fmt::Display {
    time.format("%Y-%m-%d %H:%M UTC")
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
        CentralMailRefusal::RecipientSessionClosed { .. } => "recipient session closed",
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
        MessageRefusal::SessionClosed => "recipient session closed",
        MessageRefusal::UnknownSession => "the recipient's Mac does not know the session",
        MessageRefusal::AmbiguousSession => "the recipient session is ambiguous",
        MessageRefusal::CannotSteer => "the recipient was in a turn",
    }
}
