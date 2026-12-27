//! Why an ask ended although nobody refused it, and the words the agent reads
//! for that. ACP's `cancelled` says only that no option was chosen, and
//! programs print it as a refusal.
//!
//! What a program can't hear through its answer goes to the endpoint's
//! `UnansweredAskSink`, which corrects it with a message in the same session.

use std::{collections::BTreeMap, sync::Arc};

use approval_request_protocol::{
    APPROVAL_WINDOW_HOURS, CancelReason, HolderEnding, HolderStopCause, ProviderCancellation,
    ProviderStopCause, StopReceiptEnding, TITLE_MAX_CHARACTERS,
};
use provider_session_machines::{SessionGeneration, session_owner::OwnerIncarnation};
use switchboard_approval_ports::{
    LocalApprovalRefusal, ProviderAskEnding, ReplyKind, ReplyableStopCause, TerminalRaiseRefusal,
};

use super::TurnWaitKey;
use crate::{NoAnswerCarrier, ProviderBehavior, UnansweredAskKind};

/// JSON-RPC's first implementation-defined server error code.
const NO_ANSWER_ERROR_CODE: i32 = -32_000;

/// Why an ask that nobody refused ended without an answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoAnswerReason {
    /// The deadline passed before anybody answered.
    TimedOut,
    /// The Router or Central could not put the ask to anybody.
    NotAsked,
    /// The whole request exceeded the single-message limit, so nobody was asked.
    TooLarge { bytes: usize, maximum: usize },
}

/// Option A of T-0228: when an ask is too large to show in full, nobody is
/// asked and the agent is told its size and to split it. Kept in one place so
/// another owner decision changes only this function.
#[must_use]
pub(crate) const fn on_too_large_ask(bytes: usize, maximum: usize) -> NoAnswerReason {
    NoAnswerReason::TooLarge { bytes, maximum }
}

impl NoAnswerReason {
    /// The whole tool result, for a program that passes our words to its model.
    #[must_use]
    pub fn tool_result_words(self) -> String {
        match self {
            Self::TimedOut => format!(
                "No answer: this approval request timed out after {}. Nobody refused it. \
                 It did not run. {}",
                approval_window_words(),
                self.advice_for_one()
            ),
            Self::NotAsked => format!(
                "This approval request could not be put to anyone. Nobody refused it. It did \
                 not run. {}",
                self.advice_for_one()
            ),
            Self::TooLarge { bytes, maximum } => format!(
                "This request is {}. A person can be shown at most {}, so nobody was asked. \
                 It did not run. {}",
                format_request_size(bytes),
                format_limit_size(maximum),
                self.advice_for_one()
            ),
        }
    }

    /// An ask nobody could be asked fails at once, so its agent is not invited
    /// to repeat it in a loop.
    const fn advice_for_one(self) -> &'static str {
        match self {
            Self::TimedOut => "You may ask again if you still need it.",
            Self::NotAsked => {
                "Asking again right away will most likely end the same way: go on without it if \
                 you can, or say in your answer that you are waiting for it."
            }
            Self::TooLarge { .. } => "Split it, or write the file in parts.",
        }
    }

    #[must_use]
    pub(crate) fn acp_error(self) -> agent_client_protocol::Error {
        agent_client_protocol::Error::new(NO_ANSWER_ERROR_CODE, self.tool_result_words())
    }
}

fn format_request_size(bytes: usize) -> String {
    if bytes >= 1_050_000 {
        let tenths = (bytes + 50_000) / 100_000;
        format!("{}.{} MB", tenths / 10, tenths % 10)
    } else if bytes >= 1_000_000 {
        let hundredths = (bytes + 5_000) / 10_000;
        format!("{}.{:02} MB", hundredths / 100, hundredths % 100)
    } else {
        let kilobytes = (bytes + 500) / 1_000;
        format!("{kilobytes} KB")
    }
}

fn format_limit_size(maximum: usize) -> String {
    if maximum >= 1_000_000 {
        format!("{} MB", maximum / 1_000_000)
    } else if maximum >= 100_000 {
        format!("{} KB", (maximum / 100_000) * 100)
    } else {
        format!("{} KB", (maximum / 1_000).max(1))
    }
}

/// The message that corrects a program which showed these asks as refused.
/// `more` counts the asks past the listed ones.
#[must_use]
pub fn correction_message(asks: &[UnansweredAsk], more: usize) -> String {
    if let ([ask], 0) = (asks, more) {
        let did_not_run = match ask.kind {
            UnansweredAskKind::Permission => " It did not run.",
            UnansweredAskKind::Question => "",
        };
        return format!(
            "[Switchboard] Correction to the last tool result: nobody refused it. The {}.\
             {did_not_run} {}",
            ending_words(ask),
            ask.reason.advice_for_one()
        );
    }
    let mut endings = asks.iter().map(ending_words).collect::<Vec<_>>();
    if more > 0 {
        endings.push(format!("and {more} more"));
    }
    // The reasons of the asks past the list aren't known here.
    let all_timed_out = more == 0
        && asks
            .iter()
            .all(|ask| ask.reason == NoAnswerReason::TimedOut);
    let all_too_large = more == 0
        && asks
            .iter()
            .all(|ask| matches!(ask.reason, NoAnswerReason::TooLarge { .. }));
    let any_too_large = asks
        .iter()
        .any(|ask| matches!(ask.reason, NoAnswerReason::TooLarge { .. }));
    let advice = if all_timed_out {
        "You may ask again if you still need them."
    } else if all_too_large {
        "Split them, or write the files in parts."
    } else if any_too_large {
        "For any request that was too large, split it or write the file in parts. For the others, \
         asking again right away will most likely end the same way: go on without them if you \
         can, or say in your answer that you are waiting for them."
    } else {
        "Asking again right away will most likely end the same way: go on without them if you \
         can, or say in your answer that you are waiting for them."
    };
    // A question doesn't run; the kinds of the asks past the list aren't known.
    let all_questions = more == 0
        && asks
            .iter()
            .all(|ask| ask.kind == UnansweredAskKind::Question);
    let none_ran = if all_questions {
        ""
    } else {
        " None of them ran."
    };
    format!(
        "[Switchboard] Correction to the last tool results: nobody refused these: {}.\
        {none_ran} {advice}",
        endings.join("; ")
    )
}

fn ending_words(ask: &UnansweredAsk) -> String {
    let kind = match ask.kind {
        UnansweredAskKind::Permission => "approval request",
        UnansweredAskKind::Question => "question",
    };
    let ending = match ask.reason {
        NoAnswerReason::TimedOut => {
            format!(
                "timed out after {} without an answer",
                approval_window_words()
            )
        }
        NoAnswerReason::NotAsked => "could not be put to anyone".to_owned(),
        NoAnswerReason::TooLarge { bytes, maximum } => format!(
            "is {}, over the {} limit so nobody was asked",
            format_request_size(bytes),
            format_limit_size(maximum)
        ),
    };
    format!("{kind} \"{}\" {ending}", ask.title)
}

fn approval_window_words() -> String {
    match APPROVAL_WINDOW_HOURS {
        1 => "1 hour".to_owned(),
        hours => format!("{hours} hours"),
    }
}

/// The exact run of a session whose asks are counted and corrected.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct AskingRun {
    pub provider_session_id: String,
    pub incarnation: OwnerIncarnation,
    pub generation: SessionGeneration,
}

impl From<&TurnWaitKey> for AskingRun {
    fn from(key: &TurnWaitKey) -> Self {
        Self {
            provider_session_id: key.provider_session_id.clone(),
            incarnation: key.incarnation,
            generation: key.generation,
        }
    }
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

/// What one waiting ask tells its endpoint's sink.
pub(crate) struct OpenAsk {
    run: AskingRun,
    kind: UnansweredAskKind,
    title: String,
    carrier: NoAnswerCarrier,
    sink: Option<Arc<dyn UnansweredAskSink>>,
}

impl OpenAsk {
    pub(crate) fn new(
        run: AskingRun,
        kind: UnansweredAskKind,
        title: &str,
        carriers: NoAnswerCarriers,
        sink: Option<Arc<dyn UnansweredAskSink>>,
    ) -> Self {
        Self {
            run,
            kind,
            title: title.chars().take(TITLE_MAX_CHARACTERS).collect(),
            carrier: carriers.for_kind(kind),
            sink,
        }
    }

    /// The error to answer with instead of `cancelled`, for a program that
    /// passes its words on.
    pub(crate) fn error_for(&self, reason: NoAnswerReason) -> Option<agent_client_protocol::Error> {
        match self.carrier {
            NoAnswerCarrier::ErrorCarriesReason => Some(reason.acp_error()),
            NoAnswerCarrier::CancelledThenMessage | NoAnswerCarrier::Cancelled => None,
        }
    }

    /// Asks for the correction its program needs. Call it once the answer has
    /// been handed to the connection.
    pub(crate) fn answered_without(&self, reason: NoAnswerReason) {
        let needs_message = match self.carrier {
            NoAnswerCarrier::CancelledThenMessage => true,
            NoAnswerCarrier::ErrorCarriesReason | NoAnswerCarrier::Cancelled => false,
        };
        if needs_message && let Some(sink) = &self.sink {
            sink.ask_ended_without_answer(
                self.run.clone(),
                UnansweredAsk {
                    kind: self.kind,
                    title: self.title.clone(),
                    reason,
                },
            );
        }
    }

    /// Ends an ask that exceeded the single-message offer limit immediately
    /// without entering approval custody or any fallback path.
    pub(crate) fn finish_too_large<Response>(
        self,
        bytes: usize,
        maximum: usize,
        responder: agent_client_protocol::Responder<Response>,
        response_guard: crate::approval_response_barrier::PermissionResponseGuard,
        callback_claims: &crate::provider_callback_claims::ProviderCallbackClaims,
        cancelled: impl Fn() -> Response,
    ) -> Result<(), agent_client_protocol::Error>
    where
        Response: agent_client_protocol::JsonRpcResponse,
    {
        let reason = on_too_large_ask(bytes, maximum);
        let response = self.error_for(reason).map_or_else(|| Ok(cancelled()), Err);
        let (open, queued) = response_guard.commit(|disposition| match disposition {
            crate::approval_response_barrier::ResponseCommitDisposition::Open => {
                (true, responder.respond_with_result(response))
            }
            crate::approval_response_barrier::ResponseCommitDisposition::ScopeClosed => {
                (false, responder.respond(cancelled()))
            }
            crate::approval_response_barrier::ResponseCommitDisposition::PeerWithdrawn => {
                callback_claims.retire_or_suppress_withdrawn(responder.id());
                drop(responder);
                (false, Ok(()))
            }
        });
        drop(response_guard);
        if open && queued.is_ok() {
            self.answered_without(reason);
        }
        queued
    }

    pub(crate) fn for_permission(
        request: &agent_client_protocol::schema::v1::RequestPermissionRequest,
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
        carriers: NoAnswerCarriers,
        sink: Option<Arc<dyn UnansweredAskSink>>,
    ) -> Self {
        let title = request
            .tool_call
            .fields
            .title
            .as_deref()
            .or(request.tool_call.fields.name.as_deref())
            .unwrap_or("Agent permission request");
        Self::new(
            AskingRun {
                provider_session_id: request.session_id.0.to_string(),
                incarnation,
                generation,
            },
            UnansweredAskKind::Permission,
            title,
            carriers,
            sink,
        )
    }

    pub(crate) fn finish_too_large_permission(
        self,
        bytes: usize,
        maximum: usize,
        responder: agent_client_protocol::Responder<
            agent_client_protocol::schema::v1::RequestPermissionResponse,
        >,
        response_guard: crate::approval_response_barrier::PermissionResponseGuard,
        callback_claims: &crate::provider_callback_claims::ProviderCallbackClaims,
    ) -> Result<(), agent_client_protocol::Error> {
        self.finish_too_large(
            bytes,
            maximum,
            responder,
            response_guard,
            callback_claims,
            || {
                agent_client_protocol::schema::v1::RequestPermissionResponse::new(
                    agent_client_protocol::schema::v1::RequestPermissionOutcome::Cancelled,
                )
            },
        )
    }
}

/// A count to report once the harness lock is released.
#[must_use = "the endpoint's sink waits for every change"]
pub(super) struct OpenAskReport {
    sink: Option<Arc<dyn UnansweredAskSink>>,
    count: OpenAskCount,
}

impl OpenAskReport {
    pub(super) fn send(self) {
        if let Some(sink) = self.sink {
            sink.open_asks_changed(self.count);
        }
    }
}

/// The open asks of every run, counted under the harness lock.
#[derive(Default)]
pub(super) struct OpenAskCounts {
    by_run: BTreeMap<AskingRun, usize>,
    last_order: u64,
}

impl OpenAskCounts {
    pub(super) fn opened(&mut self, ask: &OpenAsk) -> OpenAskReport {
        let open = self.by_run.get(&ask.run).copied().unwrap_or(0) + 1;
        self.report(ask, open)
    }

    /// The agent no longer waits for `ask`. Call it once for each opened ask.
    pub(super) fn closed(&mut self, ask: &OpenAsk) -> OpenAskReport {
        let open = self
            .by_run
            .get(&ask.run)
            .copied()
            .unwrap_or(0)
            .saturating_sub(1);
        self.report(ask, open)
    }

    fn report(&mut self, ask: &OpenAsk, open: usize) -> OpenAskReport {
        if open == 0 {
            self.by_run.remove(&ask.run);
        } else {
            self.by_run.insert(ask.run.clone(), open);
        }
        self.last_order += 1;
        OpenAskReport {
            sink: ask.sink.clone(),
            count: OpenAskCount {
                run: ask.run.clone(),
                open,
                order: self.last_order,
            },
        }
    }
}

/// How one program can hear that nobody answered, read once per connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoAnswerCarriers {
    permission: NoAnswerCarrier,
    question: NoAnswerCarrier,
}

impl NoAnswerCarriers {
    #[must_use]
    pub fn of(behavior: &dyn ProviderBehavior) -> Self {
        Self {
            permission: behavior.no_answer_carrier(UnansweredAskKind::Permission),
            question: behavior.no_answer_carrier(UnansweredAskKind::Question),
        }
    }

    #[must_use]
    const fn for_kind(self, kind: UnansweredAskKind) -> NoAnswerCarrier {
        match kind {
            UnansweredAskKind::Permission => self.permission,
            UnansweredAskKind::Question => self.question,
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
