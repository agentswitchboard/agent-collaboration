//! The R13 digest: one short, body-free entry per sender session a mark, accepted writes
//! counted once, every refusal, ending and delivery outcome listed once with its reason, and a
//! returned entry merged with what settled since.
use std::collections::{BTreeMap, BTreeSet};

use central_link_protocol::ReplyPayload;
use hegel::generators as gs;
use switchboard_machine_core_store::{
    EndedWrite, OutboxCancellation, OutboxCentralRefusal, OutboxWriteTarget, StoredSenderOutcome,
};
use workspace_ids::{MachineId, MessageId, RequestId, SessionRef};
use workspace_model::{
    Caller, RefusalReason, WorkspaceReply, WorkspaceResult,
    central_mail::{
        CentralMailAnswer, CentralMailRefusal, CentralMailResult, MessageOutcome, MessageRefusal,
    },
    message_wait::MessageWaitReason,
};

use super::{OutcomeDigest, WriteOutcomeEntry, WriteOutcomeSummary};
use crate::{
    custody_link::outbox_driver::{AppliedSenderNotice, FlushReport, FlushedWriteAnswer},
    outcome_summary::{CheckedWait, DeliveryExplanation},
};

fn machine() -> MachineId {
    "019f0000-0000-7000-8000-0000000000bb".parse().unwrap()
}

fn session(index: u8) -> SessionRef {
    SessionRef {
        machine_id: machine(),
        session_id: format!("sender-{index:02}").try_into().unwrap(),
    }
}

fn request(index: u8) -> RequestId {
    format!("019f0000-0000-7000-8000-0000000001{index:02x}")
        .parse()
        .unwrap()
}

fn message(index: u8) -> MessageId {
    format!("019f0000-0000-7000-8000-0000000002{index:02x}")
        .parse()
        .unwrap()
}

fn accepted(caller: &SessionRef, index: u8) -> FlushedWriteAnswer {
    FlushedWriteAnswer {
        request: request(index),
        caller: Caller::Session(caller.clone()),
        target: Some(OutboxWriteTarget::Session { to: session(9) }),
        reply: ReplyPayload::Mail(CentralMailResult::Done(CentralMailAnswer::Queued {
            message_id: message(index),
        })),
        notify_sender: true,
    }
}

fn refused(caller: &SessionRef, index: u8) -> FlushedWriteAnswer {
    FlushedWriteAnswer {
        request: request(index),
        caller: Caller::Session(caller.clone()),
        target: Some(OutboxWriteTarget::Session { to: session(9) }),
        reply: ReplyPayload::Mail(CentralMailResult::Refused(
            CentralMailRefusal::RecipientSessionEnded { target: session(9) },
        )),
        notify_sender: true,
    }
}

fn ended(caller: &SessionRef, index: u8, reason: OutboxCancellation) -> EndedWrite {
    EndedWrite {
        caller: Caller::Session(caller.clone()),
        request_id: request(index),
        target: OutboxWriteTarget::Session { to: session(9) },
        reason,
        notify_sender: true,
    }
}

fn delivery(caller: &SessionRef, index: u8, outcome: MessageOutcome) -> AppliedSenderNotice {
    AppliedSenderNotice {
        caller: Caller::Session(caller.clone()),
        notice: StoredSenderOutcome {
            inbox_message_id: message(index.wrapping_add(100)),
            message_id: message(index),
            request_id: request(index),
            outcome,
            reported_at: chrono::DateTime::from_timestamp_millis(1_763_380_800_000).unwrap(),
        },
        notify_sender: true,
    }
}

fn person() -> Caller {
    Caller::Person {
        machine_id: machine(),
        person_id: "019f0000-0000-7000-8000-0000000003aa".parse().unwrap(),
    }
}

#[test]
fn ten_accepted_writes_in_one_minute_make_one_entry_with_their_count() {
    // Arrange
    let sender = session(1);
    let mut digest = OutcomeDigest::default();

    // Act: ten flushes, each settling one write.
    for index in 0..10 {
        digest.record_flush_report(&FlushReport {
            answered: vec![accepted(&sender, index)],
            ..FlushReport::default()
        });
    }
    let taken = digest.take_all();

    // Assert
    assert_eq!(taken.len(), 1);
    let summary = &taken[&sender];
    assert_eq!(summary.accepted(), 10);
    assert_eq!(summary.format_text(), "Outbox outcomes: 10 accepted.");
    assert!(
        digest.take_all().is_empty(),
        "taken outcomes are not taken twice"
    );
}

#[test]
fn a_mixed_minute_lists_each_refusal_and_ending_with_its_reason_and_no_body() {
    // Arrange
    let sender = session(1);
    let mut digest = OutcomeDigest::default();
    let report = FlushReport {
        answered: vec![
            accepted(&sender, 1),
            accepted(&sender, 2),
            refused(&sender, 3),
        ],
        ended: vec![
            ended(&sender, 4, OutboxCancellation::NotSentWithin15Minutes),
            ended(&sender, 5, OutboxCancellation::NotConfirmedWithin15Minutes),
        ],
        sender_notices: vec![
            delivery(&sender, 6, MessageOutcome::DeliveryNotConfirmed),
            delivery(
                &sender,
                7,
                MessageOutcome::Refused {
                    reason: MessageRefusal::CannotSteer,
                },
            ),
        ],
        issues: Vec::new(),
    };

    // Act
    digest.record_flush_report(&report);
    let text = digest.take_all()[&sender].format_text();

    // Assert
    assert_eq!(
        text,
        format!(
            "Outbox outcomes: 2 accepted; refused {}: the recipient session has ended; \
             ended {}: not sent; ended {}: not confirmed, may have been delivered; \
             delivery {}: not delivered, cancelled; delivery {}: refused (the recipient was in a turn).",
            request(3),
            request(4),
            request(5),
            request(6),
            request(7),
        )
    );
}

#[test]
fn a_delivered_message_central_never_saw_read_is_worded_delivered_not_confirmed_seen() {
    // Arrange
    let sender = session(1);
    let mut digest = OutcomeDigest::default();
    let seen_unconfirmed = MessageOutcome::DeliveredSeenNotConfirmed {
        arrived_at: "2030-01-01T00:00:00Z".parse().unwrap(),
    };

    // Act
    digest.record_flush_report(&FlushReport {
        sender_notices: vec![delivery(&sender, 8, seen_unconfirmed)],
        ..FlushReport::default()
    });

    // Assert: the literal words, with no arrival time or body.
    assert_eq!(
        digest.take_all()[&sender].format_text(),
        "Outbox outcomes: 0 accepted; delivery 019f0000-0000-7000-8000-000000000108: \
         delivered, not confirmed seen."
    );
}

#[test]
fn a_message_that_still_waits_names_its_own_cutoff_and_why() {
    // Arrange: one message its Mac has not taken, one its Mac holds.
    let sender = session(1);
    let mut digest = OutcomeDigest::default();
    let still_waiting = |arrived_at| MessageOutcome::StillWaiting {
        arrived_at,
        cutoff: "2030-01-08T09:30:00Z".parse().unwrap(),
    };
    digest.record_flush_report(&FlushReport {
        sender_notices: vec![
            delivery(&sender, 8, still_waiting(None)),
            delivery(
                &sender,
                9,
                still_waiting(Some("2030-01-01T09:31:00Z".parse().unwrap())),
            ),
        ],
        ..FlushReport::default()
    });
    let mut summary = digest.take_all().remove(&sender).unwrap();

    // Act: only the message its Mac holds has a stored reason to ask for.
    let asked: Vec<_> = summary.pending_explanations().collect();
    let [explanation] = asked.as_slice() else {
        panic!("expected one question: {asked:?}")
    };
    assert_eq!(**explanation, DeliveryExplanation::Pending(message(9)));
    let unexplained = summary.format_text();
    for explanation in summary.pending_explanations() {
        *explanation = DeliveryExplanation::Checked(Some(CheckedWait {
            reason: MessageWaitReason::NotOpen,
            cutoff: "2030-01-08T09:30:00Z".parse().unwrap(),
        }));
    }

    // Assert
    let away = format!(
        "Outbox outcomes: 0 accepted; delivery {}: still waiting (trying until 2030-01-08 09:30 UTC); its Mac is away; delivery {}: still waiting (trying until 2030-01-08 09:30 UTC); ",
        request(8),
        request(9)
    );
    assert_eq!(unexplained, format!("{away}delivered, not confirmed seen."));
    assert_eq!(
        summary.format_text(),
        format!("{away}the session is not open.")
    );
}

#[test]
fn an_ending_replaces_the_still_waiting_line_for_the_same_message() {
    // Arrange
    let sender = session(1);
    let mut digest = OutcomeDigest::default();
    let waiting = MessageOutcome::StillWaiting {
        arrived_at: None,
        cutoff: "2030-01-08T09:30:00Z".parse().unwrap(),
    };

    // Act
    for outcome in [waiting, MessageOutcome::DeliveryNotConfirmed] {
        digest.record_flush_report(&FlushReport {
            sender_notices: vec![delivery(&sender, 8, outcome)],
            ..FlushReport::default()
        });
    }

    // Assert
    assert_eq!(
        digest.take_all()[&sender].format_text(),
        format!(
            "Outbox outcomes: 0 accepted; delivery {}: not delivered, cancelled.",
            request(8)
        )
    );
}

#[test]
fn failures_alone_still_state_zero_accepted_and_workspace_refusals_use_their_reason() {
    // Arrange
    let sender = session(2);
    let mut digest = OutcomeDigest::default();
    let workspace_refusal = FlushedWriteAnswer {
        request: request(1),
        caller: Caller::Session(sender.clone()),
        target: None,
        reply: ReplyPayload::Workspace(WorkspaceReply {
            result: WorkspaceResult::Refused(RefusalReason::SessionEnded),
            actors: Vec::new(),
        }),
        notify_sender: true,
    };

    // Act
    digest.record_flush_report(&FlushReport {
        answered: vec![workspace_refusal],
        ended: vec![ended(
            &sender,
            2,
            OutboxCancellation::NotSentWithin15Minutes,
        )],
        ..FlushReport::default()
    });

    // Assert
    assert_eq!(
        digest.take_all()[&sender].format_text(),
        format!(
            "Outbox outcomes: 0 accepted; refused {}: the session has ended; ended {}: not sent.",
            request(1),
            request(2)
        )
    );
}

#[test]
fn unsettled_answers_and_person_callers_record_nothing() {
    // Arrange
    let sender = session(1);
    let mut digest = OutcomeDigest::default();
    let unavailable = FlushedWriteAnswer {
        request: request(1),
        caller: Caller::Session(sender),
        target: None,
        reply: ReplyPayload::Mail(CentralMailResult::CentralUnavailable),
        notify_sender: true,
    };
    let from_person = FlushedWriteAnswer {
        caller: person(),
        ..accepted(&session(3), 2)
    };

    // Act
    digest.record_flush_report(&FlushReport {
        answered: vec![unavailable, from_person],
        ..FlushReport::default()
    });

    // Assert
    assert!(digest.take_all().is_empty());
}

#[test]
fn repeated_reports_never_count_or_list_a_request_twice() {
    // Arrange
    let sender = session(1);
    let mut digest = OutcomeDigest::default();
    let report = || FlushReport {
        answered: vec![accepted(&sender, 1), refused(&sender, 2)],
        ended: vec![ended(
            &sender,
            3,
            OutboxCancellation::NotSentWithin15Minutes,
        )],
        ..FlushReport::default()
    };

    // Act
    digest.record_flush_report(&report());
    digest.record_flush_report(&report());
    let summary = digest.take_all().remove(&sender).unwrap();

    // Assert
    assert_eq!(summary.accepted(), 1);
    assert_eq!(summary.entries().count(), 2);
    assert_eq!(summary.count(), 3);
}

#[test]
fn a_returned_entry_merges_with_outcomes_settled_while_it_was_offered() {
    // Arrange
    let sender = session(1);
    let mut digest = OutcomeDigest::default();
    digest.record_flush_report(&FlushReport {
        answered: vec![accepted(&sender, 1), refused(&sender, 2)],
        ..FlushReport::default()
    });
    let offered = digest.take_all().remove(&sender).unwrap();
    digest.record_flush_report(&FlushReport {
        answered: vec![accepted(&sender, 1), accepted(&sender, 3)],
        ..FlushReport::default()
    });

    // Act
    digest.requeue(sender.clone(), offered);
    let merged = digest.take_all().remove(&sender).unwrap();

    // Assert
    assert_eq!(
        merged.accepted(),
        2,
        "request 1 counted once across the merge"
    );
    assert_eq!(
        merged.entries().cloned().collect::<Vec<_>>(),
        vec![WriteOutcomeEntry::Refused {
            request_id: request(2),
            reason: OutboxCentralRefusal::Mail(CentralMailRefusal::RecipientSessionEnded {
                target: session(9),
            }),
        }]
    );
    digest.requeue(sender, WriteOutcomeSummary::default());
    assert!(digest.is_empty(), "an empty entry never waits");
}

/// Kinds of outcome the generated minute draws from.
const KINDS: u8 = 7;

/// The independent model: per session, the accepted request set and the last line per
/// request and kind.
#[derive(Default)]
struct Model {
    accepted: BTreeMap<u8, BTreeSet<u8>>,
    lines: BTreeMap<u8, BTreeMap<(u8, u8), u8>>,
}

#[hegel::test(test_cases = 300)]
fn any_minute_of_outcomes_makes_at_most_one_exact_entry_per_sender(case: hegel::TestCase) {
    // Arrange
    let mut digest = OutcomeDigest::default();
    let mut model = Model::default();
    let outcomes = case.draw(gs::integers::<usize>().min_value(1).max_value(50));
    let senders = case.draw(gs::integers::<u8>().min_value(1).max_value(5));

    // Act: each outcome arrives in its own report, as separate flushes in one minute do.
    for _ in 0..outcomes {
        let sender = case.draw(gs::integers::<u8>().min_value(0).max_value(senders - 1));
        let write = case.draw(gs::integers::<u8>().min_value(0).max_value(19));
        let kind = case.draw(gs::integers::<u8>().min_value(0).max_value(KINDS - 1));
        let caller = session(sender);
        let mut report = FlushReport::default();
        match kind {
            0 => report.answered.push(accepted(&caller, write)),
            1 => report.answered.push(refused(&caller, write)),
            2 => report.ended.push(ended(
                &caller,
                write,
                OutboxCancellation::NotSentWithin15Minutes,
            )),
            3 => report.ended.push(ended(
                &caller,
                write,
                OutboxCancellation::NotConfirmedWithin15Minutes,
            )),
            4 => report.sender_notices.push(delivery(
                &caller,
                write,
                MessageOutcome::Refused {
                    reason: MessageRefusal::CannotSteer,
                },
            )),
            5 => report.answered.push(FlushedWriteAnswer {
                reply: ReplyPayload::Mail(CentralMailResult::CentralUnavailable),
                ..accepted(&caller, write)
            }),
            _ => report.answered.push(FlushedWriteAnswer {
                caller: person(),
                ..accepted(&caller, write)
            }),
        }
        match kind {
            0 => {
                model.accepted.entry(sender).or_default().insert(write);
            }
            1 | 4 => {
                model
                    .lines
                    .entry(sender)
                    .or_default()
                    .insert((write, kind), kind);
            }
            2 | 3 => {
                // Both endings share one line per request; the later one stands.
                model
                    .lines
                    .entry(sender)
                    .or_default()
                    .insert((write, 2), kind);
            }
            _ => {}
        }
        digest.record_flush_report(&report);
    }
    let taken = digest.take_all();

    // Assert: one entry per sender with anything settled, none for anyone else.
    let expected_senders: BTreeSet<u8> = model
        .accepted
        .keys()
        .chain(model.lines.keys())
        .copied()
        .collect();
    assert_eq!(
        taken.keys().cloned().collect::<BTreeSet<_>>(),
        expected_senders
            .iter()
            .map(|sender| session(*sender))
            .collect()
    );
    for sender in expected_senders {
        let summary = &taken[&session(sender)];
        let accepted = model.accepted.get(&sender).map_or(0, BTreeSet::len);
        let lines = model.lines.get(&sender).cloned().unwrap_or_default();
        assert_eq!(summary.accepted(), accepted);
        assert_eq!(summary.entries().count(), lines.len());
        let text = summary.format_text();
        assert!(text.starts_with(&format!("Outbox outcomes: {accepted} accepted")));
        for ((write, _), kind) in lines {
            let words = match kind {
                1 => format!(
                    "refused {}: the recipient session has ended",
                    request(write)
                ),
                2 => format!("ended {}: not sent", request(write)),
                3 => format!("ended {}: not confirmed", request(write)),
                _ => format!(
                    "delivery {}: refused (the recipient was in a turn)",
                    request(write)
                ),
            };
            assert!(text.contains(&words), "{text} lacks {words}");
        }
    }
    assert!(digest.take_all().is_empty());
}

#[test]
fn silent_writes_skip_the_outcome_digest_while_ordinary_writes_keep_it() {
    let sender = session(1);
    let mut digest = OutcomeDigest::default();
    let silent_accepted = FlushedWriteAnswer {
        notify_sender: false,
        ..accepted(&sender, 1)
    };
    let silent_refused = FlushedWriteAnswer {
        notify_sender: false,
        ..refused(&sender, 2)
    };
    let silent_ended = EndedWrite {
        notify_sender: false,
        ..ended(&sender, 3, OutboxCancellation::NotSentWithin15Minutes)
    };
    let silent_delivery = AppliedSenderNotice {
        notify_sender: false,
        ..delivery(&sender, 4, MessageOutcome::DeliveryNotConfirmed)
    };

    let report = FlushReport {
        answered: vec![silent_accepted, silent_refused],
        ended: vec![silent_ended],
        sender_notices: vec![silent_delivery],
        issues: Vec::new(),
    };
    digest.record_flush_report(&report);
    assert!(
        digest.take_all().is_empty(),
        "notify_sender = false must never enter the sender's outcome digest"
    );
    let logged = super::silent_write_reports(&report);
    assert_eq!(logged.len(), 3);
    assert!(matches!(
        &logged[0],
        super::SilentWriteReport::Refused { request_id, .. } if *request_id == request(2)
    ));
    assert!(matches!(
        &logged[1],
        super::SilentWriteReport::Ended { request_id, .. } if *request_id == request(3)
    ));
    assert!(matches!(
        &logged[2],
        super::SilentWriteReport::DeliveryNotice { request_id, .. } if *request_id == request(4)
    ));

    let ordinary = FlushReport {
        answered: vec![accepted(&sender, 5)],
        ..FlushReport::default()
    };
    digest.record_flush_report(&ordinary);
    assert!(super::silent_write_reports(&ordinary).is_empty());
    assert_eq!(
        digest.take_all()[&sender].format_text(),
        "Outbox outcomes: 1 accepted."
    );
}
