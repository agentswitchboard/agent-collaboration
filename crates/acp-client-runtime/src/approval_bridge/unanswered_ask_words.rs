//! Human-readable words that explain to an agent why an ask ended without an answer
//! or why a person's answer could not be used.

use approval_request_protocol::APPROVAL_WINDOW_HOURS;
use provider_session_machines::unanswered_ask_queue::UnansweredAskNote;

use super::unanswered_ask_reason::{NoAnswerReason, UnansweredAsk};
use crate::UnansweredAskKind;

impl UnansweredAskNote for UnansweredAsk {
    fn carries_answer(&self) -> bool {
        matches!(self.reason, NoAnswerReason::AnswerBreaksRule { .. })
    }

    fn encoded_bytes(&self) -> usize {
        // Reserve room for `"; "` joining multiple entries in one correction message.
        ending_words(self).len().saturating_add(2)
    }
}

/// JSON-RPC's first implementation-defined server error code.
const NO_ANSWER_ERROR_CODE: i32 = -32_000;

impl NoAnswerReason {
    /// The whole tool result, for a program that passes our words to its model.
    #[must_use]
    pub fn tool_result_words(&self) -> String {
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
                format_request_size(*bytes),
                format_limit_size(*maximum),
                self.advice_for_one()
            ),
            Self::CannotShow { kind, detail } => {
                let subject = match kind {
                    UnansweredAskKind::Permission => "This approval request",
                    UnansweredAskKind::Question => "This question",
                };
                format!(
                    "{subject} {detail}. Nobody was asked. {}",
                    self.advice_for_one()
                )
            }
            Self::AnswerBreaksRule { detail } => {
                format!("{detail} {}", self.advice_for_one())
            }
        }
    }

    /// An ask nobody could be asked fails at once, so its agent is not invited
    /// to repeat it in a loop.
    pub(super) const fn advice_for_one(&self) -> &'static str {
        match self {
            Self::TimedOut => "You may ask again if you still need it.",
            Self::NotAsked => {
                "Asking again right away will most likely end the same way: go on without it if \
                 you can, or say in your answer that you are waiting for it."
            }
            Self::TooLarge { .. } => "Split it, or write the file in parts.",
            Self::CannotShow { .. } => "Ask in another way.",
            Self::AnswerBreaksRule { .. } => "Ask again with the rule in the question.",
        }
    }

    #[must_use]
    pub(crate) fn acp_error(&self) -> agent_client_protocol::Error {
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
/// Strips any NUL bytes so agent-supplied titles/details can never cause
/// `PromptText` to reject the correction prompt and block subsequent notes.
#[must_use]
pub fn correction_message(asks: &[UnansweredAsk], more: usize) -> String {
    build_correction_message(asks, more).replace('\0', "")
}

fn build_correction_message(asks: &[UnansweredAsk], more: usize) -> String {
    if let ([ask], 0) = (asks, more) {
        if let NoAnswerReason::AnswerBreaksRule { detail } = &ask.reason {
            return format!(
                "[Switchboard] Correction to the last tool result: nobody refused it. {detail} {}",
                ask.reason.advice_for_one()
            );
        }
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
    let all_cannot_show = more == 0
        && asks
            .iter()
            .all(|ask| matches!(ask.reason, NoAnswerReason::CannotShow { .. }));
    let all_breaks_rule = more == 0
        && asks
            .iter()
            .all(|ask| matches!(ask.reason, NoAnswerReason::AnswerBreaksRule { .. }));
    let advice = if all_timed_out {
        "You may ask again if you still need them.".to_owned()
    } else if all_too_large {
        "Split them, or write the files in parts.".to_owned()
    } else if all_cannot_show {
        "Ask in another way.".to_owned()
    } else if all_breaks_rule {
        "Ask again with the rule in the question.".to_owned()
    } else {
        mixed_list_advice(asks, more)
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
    let ending = match &ask.reason {
        NoAnswerReason::TimedOut => {
            format!(
                "timed out after {} without an answer",
                approval_window_words()
            )
        }
        NoAnswerReason::NotAsked => "could not be put to anyone".to_owned(),
        NoAnswerReason::TooLarge { bytes, maximum } => format!(
            "is {}, over the {} limit so nobody was asked",
            format_request_size(*bytes),
            format_limit_size(*maximum)
        ),
        NoAnswerReason::CannotShow { detail, .. } => {
            format!("{detail}, so nobody was asked")
        }
        NoAnswerReason::AnswerBreaksRule { detail } => {
            format!("received an answer that broke a rule ({detail})")
        }
    };
    format!("{kind} \"{}\" {ending}", ask.title)
}

fn mixed_list_advice(asks: &[UnansweredAsk], more: usize) -> String {
    let any_breaks_rule = asks
        .iter()
        .any(|ask| matches!(ask.reason, NoAnswerReason::AnswerBreaksRule { .. }));
    let any_too_large = asks
        .iter()
        .any(|ask| matches!(ask.reason, NoAnswerReason::TooLarge { .. }));
    let any_cannot_show = asks
        .iter()
        .any(|ask| matches!(ask.reason, NoAnswerReason::CannotShow { .. }));
    let any_timed_out = asks
        .iter()
        .any(|ask| ask.reason == NoAnswerReason::TimedOut);
    let any_not_asked = asks
        .iter()
        .any(|ask| ask.reason == NoAnswerReason::NotAsked);

    if !any_breaks_rule && !any_too_large && !any_cannot_show {
        return "Asking again right away will most likely end the same way: go on without them \
                if you can, or say in your answer that you are waiting for them."
            .to_owned();
    }

    let mut parts = Vec::new();
    if any_breaks_rule {
        parts.push(
            "For any question whose answer broke a rule: Ask again with the rule in the question.",
        );
    }
    if any_too_large {
        parts.push("For any request that was too large, split it or write the file in parts.");
    }
    if any_cannot_show {
        parts.push("For any ask that could not be shown, ask in another way.");
    }
    if any_not_asked || more > 0 {
        parts.push(
            "For the others, asking again right away will most likely end the same way: go on \
             without them if you can, or say in your answer that you are waiting for them.",
        );
    } else if any_timed_out {
        parts.push("For any ask that timed out, you may ask again if you still need it.");
    }
    parts.join(" ")
}

fn approval_window_words() -> String {
    match APPROVAL_WINDOW_HOURS {
        1 => "1 hour".to_owned(),
        hours => format!("{hours} hours"),
    }
}
