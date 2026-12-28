//! Typed reasons why an ask ended without an answer, plus the carrier and sink
//! types that tell an agent why nobody answered.

use approval_request_protocol::{
    CancelReason, HolderEnding, HolderStopCause, ProviderCancellation, ProviderStopCause,
    StopReceiptEnding,
};
use provider_session_machines::{SessionGeneration, session_owner::OwnerIncarnation};
use switchboard_approval_ports::{
    LocalApprovalRefusal, ProviderAskEnding, ReplyKind, ReplyableStopCause, TerminalRaiseRefusal,
    UncarriableAsk,
};

use crate::{NoAnswerCarrier, ProviderBehavior, UnansweredAskKind};

/// Why an ask that nobody refused ended without an answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NoAnswerReason {
    /// The deadline passed before anybody answered.
    TimedOut,
    /// The Router or Central could not put the ask to anybody.
    NotAsked,
    /// The whole request exceeded the single-message limit, so nobody was asked.
    TooLarge { bytes: usize, maximum: usize },
    /// The ask has a shape or rule that cannot be shown to a person, so nobody was asked.
    CannotShow {
        kind: UnansweredAskKind,
        detail: String,
    },
    /// A person answered the question, but the answer broke a form rule.
    AnswerBreaksRule { detail: String },
}

/// Option A of T-0228: when an ask is too large to show in full, nobody is
/// asked and the agent is told its size and to split it. Kept in one place so
/// another owner decision changes only this function.
#[must_use]
pub(crate) const fn on_too_large_ask(bytes: usize, maximum: usize) -> NoAnswerReason {
    NoAnswerReason::TooLarge { bytes, maximum }
}

/// When an ask cannot be shown to a person (unsupported field kind, no fields,
/// too many fields or options, impossible rule, or non-session form), nobody is
/// asked and the agent hears the true reason without cancelling its turn.
#[must_use]
pub(crate) fn on_unshowable_ask(
    kind: UnansweredAskKind,
    uncarriable: &UncarriableAsk,
) -> NoAnswerReason {
    let detail = match uncarriable {
        UncarriableAsk::InvalidOffer(shape) | UncarriableAsk::InvalidAnswer(shape) => {
            shape.to_string()
        }
        other => other.to_string(),
    };
    NoAnswerReason::CannotShow { kind, detail }
}

/// The exact run of a session whose asks are counted and corrected.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct AskingRun {
    pub provider_session_id: String,
    pub incarnation: OwnerIncarnation,
    pub generation: SessionGeneration,
}

/// An ask that ended although nobody refused it, whose program showed its model
/// a refusal. Its answer has been handed to the connection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnansweredAsk {
    pub kind: UnansweredAskKind,
    pub title: String,
    pub reason: NoAnswerReason,
}

/// How many asks of one run wait for an answer. A higher `order` was counted
/// later, whichever report arrives first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenAskCount {
    pub run: AskingRun,
    pub open: usize,
    pub order: u64,
}

/// Corrects a program that shows every ask without an answer as a refusal.
/// Called from inside approval custody: neither call may block or call back.
pub trait UnansweredAskSink: Send + Sync {
    fn ask_ended_without_answer(&self, run: AskingRun, ask: UnansweredAsk);
    /// Follows every change of a run's open asks.
    fn open_asks_changed(&self, count: OpenAskCount);
}

/// How one program can hear that nobody answered, read once per connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoAnswerCarriers {
    permission: NoAnswerCarrier,
    question: NoAnswerCarrier,
    unshowable_permission: NoAnswerCarrier,
    unshowable_question: NoAnswerCarrier,
}

impl NoAnswerCarriers {
    #[must_use]
    pub fn of(behavior: &dyn ProviderBehavior) -> Self {
        Self {
            permission: behavior.no_answer_carrier(UnansweredAskKind::Permission),
            question: behavior.no_answer_carrier(UnansweredAskKind::Question),
            unshowable_permission: behavior.unshowable_carrier(UnansweredAskKind::Permission),
            unshowable_question: behavior.unshowable_carrier(UnansweredAskKind::Question),
        }
    }

    #[must_use]
    pub(crate) const fn for_ask(
        self,
        kind: UnansweredAskKind,
        reason: &NoAnswerReason,
    ) -> NoAnswerCarrier {
        match (kind, reason) {
            (UnansweredAskKind::Permission, NoAnswerReason::CannotShow { .. }) => {
                self.unshowable_permission
            }
            (UnansweredAskKind::Question, NoAnswerReason::CannotShow { .. }) => {
                self.unshowable_question
            }
            (UnansweredAskKind::Permission, _) => self.permission,
            (UnansweredAskKind::Question, _) => self.question,
        }
    }
}

/// `None` when somebody decided, or when the ask ended because the agent's own
/// work was stopped: then there is nothing to correct.
#[must_use]
pub fn no_answer_reason(reply: &ReplyKind) -> Option<NoAnswerReason> {
    match reply {
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { ending }) => {
            reason_of_ending(ending)
        }
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion { ending }) => {
            reason_of_ending(ending)
        }
        ReplyKind::LocalRefusal(refusal) => reason_of_local_refusal(*refusal),
    }
}

fn reason_of_ending<Answer>(
    ending: &HolderEnding<Answer, ProviderCancellation>,
) -> Option<NoAnswerReason> {
    match ending {
        HolderEnding::Decided { .. } => None,
        HolderEnding::TimedOut {} => Some(NoAnswerReason::TimedOut),
        HolderEnding::Cancelled { reason } => match reason {
            ProviderCancellation::Stopped { cause } => match cause {
                ProviderStopCause::TurnStopped
                | ProviderStopCause::AskReplaced
                | ProviderStopCause::AskWithdrawn
                | ProviderStopCause::SessionClosed
                | ProviderStopCause::ProviderConnectionLost => None,
                ProviderStopCause::HolderRefusedLocally => Some(NoAnswerReason::NotAsked),
            },
            ProviderCancellation::RequesterGone {} | ProviderCancellation::EnrollmentEnded {} => {
                Some(NoAnswerReason::NotAsked)
            }
            ProviderCancellation::SessionEnded {} => None,
        },
    }
}

fn reason_of_local_refusal(refusal: LocalApprovalRefusal) -> Option<NoAnswerReason> {
    match refusal {
        LocalApprovalRefusal::UnregisteredSessionBinding
        | LocalApprovalRefusal::UnknownCentralSession
        | LocalApprovalRefusal::WaitNotSaved => Some(NoAnswerReason::NotAsked),
        LocalApprovalRefusal::WaitStopped(cause) => match cause {
            ReplyableStopCause::TurnStopped
            | ReplyableStopCause::SessionClosed
            | ReplyableStopCause::AskReplaced => None,
        },
        LocalApprovalRefusal::RaiseRefused(refusal) => match refusal {
            TerminalRaiseRefusal::InvalidCall
            | TerminalRaiseRefusal::ContentsDiffer
            | TerminalRaiseRefusal::TooManyOutstanding => Some(NoAnswerReason::NotAsked),
            TerminalRaiseRefusal::AlreadyStopped | TerminalRaiseRefusal::SessionEnded => None,
            TerminalRaiseRefusal::AlreadyEnded(ending) => match ending {
                StopReceiptEnding::TimedOut {} => Some(NoAnswerReason::TimedOut),
                StopReceiptEnding::DecidedEarlier {} => None,
                StopReceiptEnding::Cancelled { reason } => match reason {
                    CancelReason::Stopped { cause } => match cause {
                        HolderStopCause::TurnStopped
                        | HolderStopCause::AskReplaced
                        | HolderStopCause::AskWithdrawn
                        | HolderStopCause::SessionClosed
                        | HolderStopCause::ProviderConnectionLost => None,
                        HolderStopCause::HolderRefusedLocally => Some(NoAnswerReason::NotAsked),
                    },
                    CancelReason::RequesterGone {} | CancelReason::EnrollmentEnded {} => {
                        Some(NoAnswerReason::NotAsked)
                    }
                    CancelReason::SessionEnded {} => None,
                },
            },
        },
    }
}
