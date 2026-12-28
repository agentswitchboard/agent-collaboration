//! T-0185: which endings mean that nobody answered, over every reply custody
//! can hand over, and the words the agent reads for them.

use approval_request_protocol::{
    CancelReason, DecidedBy, HolderEnding, HolderStopCause, OfferedOptionId, ProviderCancellation,
    ProviderStopCause, QuestionAnswer, StopReceiptEnding,
};
use switchboard_approval_ports::{
    LocalApprovalRefusal, ProviderAskEnding, ReplyKind, ReplyableStopCause, TerminalRaiseRefusal,
};

use super::{
    NoAnswerReason::{self, NotAsked, TimedOut},
    UnansweredAsk, correction_message, no_answer_reason,
};
use crate::UnansweredAskKind;

fn person() -> DecidedBy {
    DecidedBy::Person {
        person_id: "01900000-0000-7000-8000-000000000099"
            .parse()
            .expect("person id"),
    }
}

fn permission(ending: HolderEnding<OfferedOptionId, ProviderCancellation>) -> ReplyKind {
    ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { ending })
}

fn question(ending: HolderEnding<QuestionAnswer, ProviderCancellation>) -> ReplyKind {
    ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion { ending })
}

#[test]
fn a_decided_ask_has_an_answer() {
    let refused_or_allowed = permission(HolderEnding::Decided {
        answer: OfferedOptionId::new(1).expect("option"),
        by: person(),
    });
    let declined = question(HolderEnding::Decided {
        answer: QuestionAnswer::Declined {},
        by: person(),
    });
    assert_eq!(no_answer_reason(&refused_or_allowed), None);
    assert_eq!(no_answer_reason(&declined), None);
}

#[test]
fn a_deadline_that_passed_is_a_timeout_for_a_permission_and_a_question() {
    assert_eq!(
        no_answer_reason(&permission(HolderEnding::TimedOut {})),
        Some(TimedOut)
    );
    assert_eq!(
        no_answer_reason(&question(HolderEnding::TimedOut {})),
        Some(TimedOut)
    );
}

#[test]
fn a_cancelled_ask_was_not_asked_unless_the_agents_own_work_stopped() {
    let stopped = |cause| ProviderCancellation::Stopped { cause };
    let expectations: [(ProviderCancellation, Option<NoAnswerReason>); 9] = [
        (stopped(ProviderStopCause::TurnStopped), None),
        (stopped(ProviderStopCause::AskReplaced), None),
        (stopped(ProviderStopCause::AskWithdrawn), None),
        (stopped(ProviderStopCause::SessionClosed), None),
        (stopped(ProviderStopCause::ProviderConnectionLost), None),
        (
            stopped(ProviderStopCause::HolderRefusedLocally),
            Some(NotAsked),
        ),
        (ProviderCancellation::RequesterGone {}, Some(NotAsked)),
        (ProviderCancellation::SessionEnded {}, None),
        (ProviderCancellation::EnrollmentEnded {}, Some(NotAsked)),
    ];
    for (reason, expected) in expectations {
        for reply in [
            permission(HolderEnding::Cancelled { reason }),
            question(HolderEnding::Cancelled { reason }),
        ] {
            assert_eq!(no_answer_reason(&reply), expected, "{reply:?}");
        }
    }
}

#[test]
fn a_local_refusal_was_not_asked_unless_the_wait_stopped_or_central_had_an_ending() {
    use TerminalRaiseRefusal::{
        AlreadyEnded, AlreadyStopped, ContentsDiffer, InvalidCall, SessionEnded, TooManyOutstanding,
    };
    let raise = LocalApprovalRefusal::RaiseRefused;
    let cancelled = |reason| raise(AlreadyEnded(StopReceiptEnding::Cancelled { reason }));
    let stopped = |cause| cancelled(CancelReason::Stopped { cause });
    let expectations = [
        (
            LocalApprovalRefusal::UnregisteredSessionBinding,
            Some(NotAsked),
        ),
        (LocalApprovalRefusal::UnknownCentralSession, Some(NotAsked)),
        (LocalApprovalRefusal::WaitNotSaved, Some(NotAsked)),
        (
            LocalApprovalRefusal::WaitStopped(ReplyableStopCause::TurnStopped),
            None,
        ),
        (
            LocalApprovalRefusal::WaitStopped(ReplyableStopCause::SessionClosed),
            None,
        ),
        (
            LocalApprovalRefusal::WaitStopped(ReplyableStopCause::AskReplaced),
            None,
        ),
        (raise(InvalidCall), Some(NotAsked)),
        (raise(ContentsDiffer), Some(NotAsked)),
        (raise(TooManyOutstanding), Some(NotAsked)),
        (raise(AlreadyStopped), None),
        (raise(SessionEnded), None),
        (
            raise(AlreadyEnded(StopReceiptEnding::TimedOut {})),
            Some(TimedOut),
        ),
        (
            raise(AlreadyEnded(StopReceiptEnding::DecidedEarlier {})),
            None,
        ),
        (stopped(HolderStopCause::TurnStopped), None),
        (stopped(HolderStopCause::AskReplaced), None),
        (stopped(HolderStopCause::AskWithdrawn), None),
        (stopped(HolderStopCause::SessionClosed), None),
        (stopped(HolderStopCause::ProviderConnectionLost), None),
        (
            stopped(HolderStopCause::HolderRefusedLocally),
            Some(NotAsked),
        ),
        (cancelled(CancelReason::RequesterGone {}), Some(NotAsked)),
        (cancelled(CancelReason::SessionEnded {}), None),
        (cancelled(CancelReason::EnrollmentEnded {}), Some(NotAsked)),
    ];
    for (refusal, expected) in expectations {
        let reply = ReplyKind::LocalRefusal(refusal);
        assert_eq!(no_answer_reason(&reply), expected, "{reply:?}");
    }
}

#[test]
fn the_words_say_that_nobody_refused_and_why_there_is_no_answer() {
    assert_eq!(
        TimedOut.tool_result_words(),
        "No answer: this approval request timed out after 1 hour. Nobody refused it. It did not \
         run. You may ask again if you still need it."
    );
    assert_eq!(
        NotAsked.tool_result_words(),
        "This approval request could not be put to anyone. Nobody refused it. It did not run. \
         Asking again right away will most likely end the same way: go on without it if you can, \
         or say in your answer that you are waiting for it."
    );
}

#[test]
fn a_correction_names_its_ask_and_lists_several_in_one_message() {
    let ask = |kind, title: &str, reason| UnansweredAsk {
        kind,
        title: title.to_owned(),
        reason,
    };
    let run_tests = ask(UnansweredAskKind::Permission, "Run tests", TimedOut);
    let pick = ask(UnansweredAskKind::Question, "Which branch?", NotAsked);

    assert_eq!(
        correction_message(std::slice::from_ref(&run_tests), 0),
        "[Switchboard] Correction to the last tool result: nobody refused it. The approval \
         request \"Run tests\" timed out after 1 hour without an answer. It did not run. You may \
         ask again if you still need it."
    );
    assert_eq!(
        correction_message(std::slice::from_ref(&pick), 0),
        "[Switchboard] Correction to the last tool result: nobody refused it. The question \
         \"Which branch?\" could not be put to anyone. Asking again right away will most likely \
         end the same way: go on without it if you can, or say in your answer that you are \
         waiting for it."
    );
    assert_eq!(
        correction_message(&[run_tests, pick], 3),
        "[Switchboard] Correction to the last tool results: nobody refused these: approval \
         request \"Run tests\" timed out after 1 hour without an answer; question \"Which \
         branch?\" could not be put to anyone; and 3 more. None of them ran. Asking again right \
         away will most likely end the same way: go on without them if you can, or say in your \
         answer that you are waiting for them."
    );
}

#[test]
fn several_asks_may_be_repeated_only_when_all_are_known_to_have_timed_out() {
    let ended = |reason| UnansweredAsk {
        kind: UnansweredAskKind::Permission,
        title: "Run tests".to_owned(),
        reason,
    };
    for (asks, more, may_ask_again) in [
        ([ended(TimedOut), ended(TimedOut)], 0, true),
        ([ended(TimedOut), ended(TimedOut)], 1, false),
        ([ended(TimedOut), ended(NotAsked)], 0, false),
        ([ended(NotAsked), ended(NotAsked)], 0, false),
    ] {
        let message = correction_message(&asks, more);
        assert_eq!(
            message.contains("You may ask again if you still need them."),
            may_ask_again,
            "{message}"
        );
        assert_eq!(
            message.contains("Asking again right away will most likely end the same way"),
            !may_ask_again,
            "{message}"
        );
    }
}

#[test]
fn only_a_list_that_may_hold_an_approval_request_says_that_nothing_ran() {
    let ask = |kind| UnansweredAsk {
        kind,
        title: "Which branch?".to_owned(),
        reason: TimedOut,
    };
    let question = || ask(UnansweredAskKind::Question);
    let permission = || ask(UnansweredAskKind::Permission);

    let questions = correction_message(&[question(), question()], 0);
    assert_eq!(
        questions,
        "[Switchboard] Correction to the last tool results: nobody refused these: question \
         \"Which branch?\" timed out after 1 hour without an answer; question \"Which branch?\" \
         timed out after 1 hour without an answer. You may ask again if you still need them."
    );
    for message in [
        correction_message(&[question(), question()], 1),
        correction_message(&[question(), permission()], 0),
    ] {
        assert!(message.contains(" None of them ran. "), "{message}");
    }
}

#[test]
fn too_large_words_name_size_and_split_advice_in_single_and_batched_corrections() {
    let reason = NoAnswerReason::TooLarge {
        bytes: 1_400_000,
        maximum: approval_request_protocol::APPROVAL_OFFER_MAX_BYTES,
    };
    assert_eq!(
        reason.tool_result_words(),
        "This request is 1.4 MB. A person can be shown at most 1 MB, so nobody was asked. \
         It did not run. Split it, or write the file in parts."
    );

    let big_perm = UnansweredAsk {
        kind: UnansweredAskKind::Permission,
        title: "Write huge file".to_owned(),
        reason,
    };
    let single = correction_message(std::slice::from_ref(&big_perm), 0);
    assert!(
        single.contains("is 1.4 MB, over the 1 MB limit so nobody was asked"),
        "{single}"
    );
    assert!(
        single.contains("Split it, or write the file in parts."),
        "{single}"
    );

    let timed_out = UnansweredAsk {
        kind: UnansweredAskKind::Permission,
        title: "Run tests".to_owned(),
        reason: TimedOut,
    };
    let mixed = correction_message(&[big_perm.clone(), timed_out], 0);
    assert!(mixed.contains("1.4 MB"), "{mixed}");
    assert!(mixed.contains("split it"), "{mixed}");

    let all_big = correction_message(&[big_perm.clone(), big_perm], 0);
    assert!(all_big.contains("1.4 MB"), "{all_big}");
    assert!(
        all_big.contains("Split them, or write the files in parts."),
        "{all_big}"
    );
}

#[test]
fn question_and_boundary_too_large_words_name_the_limit_that_counts() {
    let question_950kb = NoAnswerReason::TooLarge {
        bytes: 950_000,
        maximum: approval_request_protocol::QUESTION_OFFER_MAX_BYTES,
    };
    assert_eq!(
        question_950kb.tool_result_words(),
        "This request is 950 KB. A person can be shown at most 900 KB, so nobody was asked. \
         It did not run. Split it, or write the file in parts."
    );
    let q_correction = correction_message(
        &[UnansweredAsk {
            kind: UnansweredAskKind::Question,
            title: "Big question".to_owned(),
            reason: question_950kb,
        }],
        0,
    );
    assert!(
        q_correction.contains("is 950 KB, over the 900 KB limit so nobody was asked"),
        "{q_correction}"
    );
    assert!(!q_correction.contains("1 MB"), "{q_correction}");

    let smallest_over_question = NoAnswerReason::TooLarge {
        bytes: approval_request_protocol::QUESTION_OFFER_MAX_BYTES + 1,
        maximum: approval_request_protocol::QUESTION_OFFER_MAX_BYTES,
    };
    assert!(
        smallest_over_question
            .tool_result_words()
            .contains("This request is 909 KB. A person can be shown at most 900 KB"),
        "{}",
        smallest_over_question.tool_result_words()
    );
    let smallest_q_corr = correction_message(
        &[UnansweredAsk {
            kind: UnansweredAskKind::Question,
            title: "Boundary question".to_owned(),
            reason: smallest_over_question,
        }],
        0,
    );
    assert!(
        smallest_q_corr.contains("is 909 KB, over the 900 KB limit so nobody was asked"),
        "{smallest_q_corr}"
    );

    let smallest_over_permission = NoAnswerReason::TooLarge {
        bytes: approval_request_protocol::APPROVAL_OFFER_MAX_BYTES + 1,
        maximum: approval_request_protocol::APPROVAL_OFFER_MAX_BYTES,
    };
    assert!(
        smallest_over_permission
            .tool_result_words()
            .contains("This request is 1.04 MB. A person can be shown at most 1 MB"),
        "{}",
        smallest_over_permission.tool_result_words()
    );
}

#[test]
fn cannot_show_and_answer_breaks_rule_words_match_single_and_batched_contracts() {
    let photo = NoAnswerReason::CannotShow {
        kind: UnansweredAskKind::Question,
        detail: "has a kind of field that cannot be shown (\"photo\")".to_owned(),
    };
    assert_eq!(
        photo.tool_result_words(),
        "This question has a kind of field that cannot be shown (\"photo\"). Nobody was asked. \
         Ask in another way."
    );
    let photo_corr = correction_message(
        &[UnansweredAsk {
            kind: UnansweredAskKind::Question,
            title: "Upload photo".to_owned(),
            reason: photo,
        }],
        0,
    );
    assert_eq!(
        photo_corr,
        "[Switchboard] Correction to the last tool result: nobody refused it. The question \
         \"Upload photo\" has a kind of field that cannot be shown (\"photo\"), so nobody was \
         asked. Ask in another way."
    );

    let broken = NoAnswerReason::AnswerBreaksRule {
        detail: "The answer to \"Port\" was 99999. The form allows 1 to 65535.".to_owned(),
    };
    assert_eq!(
        broken.tool_result_words(),
        "The answer to \"Port\" was 99999. The form allows 1 to 65535. Ask again with the rule \
         in the question."
    );
    let broken_corr = correction_message(
        &[UnansweredAsk {
            kind: UnansweredAskKind::Question,
            title: "Configure port".to_owned(),
            reason: broken,
        }],
        0,
    );
    assert_eq!(
        broken_corr,
        "[Switchboard] Correction to the last tool result: nobody refused it. The answer to \
         \"Port\" was 99999. The form allows 1 to 65535. Ask again with the rule in the question."
    );

    // Mixed lists with a broken rule always give the broken-rule advice and accurate per-kind
    // advice for the other entries.
    let broken_ask = UnansweredAsk {
        kind: UnansweredAskKind::Question,
        title: "Configure port".to_owned(),
        reason: NoAnswerReason::AnswerBreaksRule {
            detail: "The answer to \"Port\" was 99999. The form allows 1 to 65535.".to_owned(),
        },
    };
    let timed_out_ask = UnansweredAsk {
        kind: UnansweredAskKind::Permission,
        title: "Run tests".to_owned(),
        reason: TimedOut,
    };
    let too_large_ask = UnansweredAsk {
        kind: UnansweredAskKind::Permission,
        title: "Big write".to_owned(),
        reason: NoAnswerReason::TooLarge {
            bytes: 1_400_000,
            maximum: approval_request_protocol::APPROVAL_OFFER_MAX_BYTES,
        },
    };
    let mixed_broken_timed_out =
        correction_message(&[broken_ask.clone(), timed_out_ask.clone()], 0);
    assert!(
        mixed_broken_timed_out.contains("Ask again with the rule in the question."),
        "{mixed_broken_timed_out}"
    );
    assert!(
        mixed_broken_timed_out.contains("timed out, you may ask again"),
        "{mixed_broken_timed_out}"
    );
    assert!(
        !mixed_broken_timed_out
            .contains("Asking again right away will most likely end the same way"),
        "{mixed_broken_timed_out}"
    );

    let mixed_all_three =
        correction_message(&[broken_ask.clone(), too_large_ask, timed_out_ask], 0);
    assert!(
        mixed_all_three.contains("Ask again with the rule in the question."),
        "{mixed_all_three}"
    );
    assert!(mixed_all_three.contains("split it"), "{mixed_all_three}");
    assert!(
        mixed_all_three.contains("timed out, you may ask again"),
        "{mixed_all_three}"
    );

    let mixed_with_more = correction_message(&[broken_ask], 2);
    assert!(
        mixed_with_more.contains("Ask again with the rule in the question."),
        "{mixed_with_more}"
    );
    assert!(mixed_with_more.contains("and 2 more"), "{mixed_with_more}");
}

#[test]
fn correction_message_strips_nul_characters_from_single_and_batched_notes() {
    let nul_broken = UnansweredAsk {
        kind: UnansweredAskKind::Question,
        title: "Bad\0title".to_owned(),
        reason: NoAnswerReason::AnswerBreaksRule {
            detail: "The answer to \"Po\0rt\" was 99999.".to_owned(),
        },
    };
    let nul_unshowable = UnansweredAsk {
        kind: UnansweredAskKind::Question,
        title: "Other\0ask".to_owned(),
        reason: NoAnswerReason::CannotShow {
            kind: UnansweredAskKind::Question,
            detail: "could not be read: bad\0field".to_owned(),
        },
    };
    for msg in [
        correction_message(std::slice::from_ref(&nul_broken), 0),
        correction_message(std::slice::from_ref(&nul_unshowable), 0),
        correction_message(&[nul_broken, nul_unshowable], 0),
    ] {
        assert!(!msg.contains('\0'), "NUL leaked into correction: {msg:?}");
        assert!(
            session_event_model::PromptContent::text(msg.clone()).is_ok(),
            "PromptContent::text rejected correction: {msg:?}"
        );
    }
}
