use super::{
    DirectHandoff, DirectHandoffMachine, Handoff, HandoffEffect, HandoffEvent, HandoffReceiptState,
    HandoffRefusal, NoticeAttemptId, NoticePreTakeRefusal, NoticeRefusalReason, NoticeUncertainty,
    NoticeWriteOutcome,
};
use hegel::generators as gs;
use state_machine_core::{
    StateMachine, StateTag, TransitionError, check_state_machine_transitions,
};
use switchboard_machine_core_store::HandoffReceiptRejection;
use workspace_model::{Timestamp, central_mail::ReceiptResult};

const CUTOFF: i64 = 60_000;

#[test]
fn a_provider_refusing_the_taken_steer_owes_the_sender_the_cannot_steer_receipt() {
    // The writer took the notice and the provider then refused the steer:
    // nothing was written, before or after the delivery window closed.
    for now in [at(5), at(CUTOFF + 1)] {
        let claim = attempt(1);
        let writing = Handoff {
            expires_at: at(CUTOFF),
            phase: DirectHandoff::Writing { attempt: claim },
        };
        let (settled, effects) = DirectHandoffMachine::transition(
            &writing,
            HandoffEvent::WriteFinished {
                attempt: claim,
                outcome: NoticeWriteOutcome::SteerRefused,
                now,
            },
        )
        .unwrap();
        assert_eq!(
            settled.phase,
            notice_refused(HandoffReceiptState::Owed),
            "at {now:?}"
        );
        assert_eq!(effects, [HandoffEffect::WakeReceiptPump]);
    }
}

#[test]
fn a_steer_the_provider_did_not_inject_stays_eligible_for_a_later_notice() {
    let claim = attempt(1);
    let writing = Handoff {
        expires_at: at(CUTOFF),
        phase: DirectHandoff::Writing { attempt: claim },
    };
    let (settled, effects) = DirectHandoffMachine::transition(
        &writing,
        HandoffEvent::WriteFinished {
            attempt: claim,
            outcome: NoticeWriteOutcome::SteerNotInjected,
            now: at(5),
        },
    )
    .unwrap();
    assert_eq!(settled.phase, DirectHandoff::Waiting);
    assert!(effects.is_empty());
}

#[test]
fn cannot_steer_owes_the_sender_a_refusal_and_never_offers_the_notice_again() {
    let claim = attempt(1);
    let writing = Handoff {
        expires_at: at(CUTOFF),
        phase: DirectHandoff::Writing { attempt: claim },
    };
    let refused = HandoffEvent::WriteFinished {
        attempt: claim,
        outcome: NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer),
        now: at(5),
    };
    let (settled, effects) = DirectHandoffMachine::transition(&writing, refused).unwrap();
    assert_eq!(settled.phase, notice_refused(HandoffReceiptState::Owed));
    assert_eq!(effects, [HandoffEffect::WakeReceiptPump]);
    assert!(!settled.is_terminal());
    for later in [
        HandoffEvent::RecoverWriting,
        HandoffEvent::EligibleAtMark {
            attempt: attempt(2),
            now: at(30),
        },
    ] {
        assert!(matches!(
            DirectHandoffMachine::transition(&settled, later),
            Err(TransitionError::NotAllowed { .. })
        ));
    }

    let (answered, effects) = DirectHandoffMachine::transition(
        &settled,
        HandoffEvent::ReceiptAnswered {
            result: ReceiptResult::Recorded,
        },
    )
    .unwrap();
    assert_eq!(
        answered.phase,
        notice_refused(HandoffReceiptState::Recorded)
    );
    assert!(effects.is_empty());
    assert!(answered.is_terminal());
    assert!(matches!(
        DirectHandoffMachine::transition(
            &answered,
            HandoffEvent::ReceiptAnswered {
                result: ReceiptResult::Recorded,
            },
        ),
        Err(TransitionError::NotAllowed { .. })
    ));
}

fn notice_refused(receipt: HandoffReceiptState) -> DirectHandoff {
    DirectHandoff::NoticeRefused {
        reason: NoticeRefusalReason::CannotSteer,
        receipt,
    }
}

fn at(millis: i64) -> Timestamp {
    Timestamp::from_timestamp_millis(millis).unwrap()
}

fn attempt(sequence: u8) -> NoticeAttemptId {
    NoticeAttemptId::try_from(format!("019f0000-0000-7000-8000-{sequence:012x}")).unwrap()
}

fn seen(completed_at: Timestamp) -> DirectHandoff {
    DirectHandoff::Seen {
        completed_at,
        receipt: HandoffReceiptState::Owed,
    }
}

fn events(active: NoticeAttemptId, stale: NoticeAttemptId) -> [HandoffEvent; 21] {
    let before = at(CUTOFF - 1);
    let cutoff = at(CUTOFF);
    let after = at(CUTOFF + 1);
    let written = NoticeWriteOutcome::Written { taken_at: before };
    let missed = NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RejectedBeforeTake);
    [
        HandoffEvent::SessionClosed,
        HandoffEvent::EligibleAtMark {
            attempt: active,
            now: before,
        },
        HandoffEvent::EligibleAtMark {
            attempt: stale,
            now: before,
        },
        HandoffEvent::EligibleAtMark {
            attempt: active,
            now: cutoff,
        },
        HandoffEvent::Cutoff { now: before },
        HandoffEvent::Cutoff { now: cutoff },
        HandoffEvent::WriteFinished {
            attempt: active,
            outcome: written,
            now: after,
        },
        HandoffEvent::WriteFinished {
            attempt: stale,
            outcome: written,
            now: after,
        },
        HandoffEvent::WriteFinished {
            attempt: active,
            outcome: NoticeWriteOutcome::Written { taken_at: cutoff },
            now: after,
        },
        HandoffEvent::WriteFinished {
            attempt: active,
            outcome: missed,
            now: before,
        },
        HandoffEvent::WriteFinished {
            attempt: active,
            outcome: missed,
            now: cutoff,
        },
        HandoffEvent::WriteFinished {
            attempt: active,
            outcome: NoticeWriteOutcome::SteerNotInjected,
            now: before,
        },
        HandoffEvent::WriteFinished {
            attempt: active,
            outcome: NoticeWriteOutcome::SteerNotInjected,
            now: cutoff,
        },
        HandoffEvent::WriteFinished {
            attempt: active,
            outcome: NoticeWriteOutcome::SteerRefused,
            now: before,
        },
        HandoffEvent::WriteFinished {
            attempt: active,
            outcome: NoticeWriteOutcome::NotKnown(NoticeUncertainty::WriterOutcomeLost),
            now: after,
        },
        HandoffEvent::RecoverWriting,
        HandoffEvent::WriteFinished {
            attempt: active,
            outcome: NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer),
            now: before,
        },
        HandoffEvent::ReceiptAnswered {
            result: ReceiptResult::Recorded,
        },
        HandoffEvent::ReceiptAnswered {
            result: ReceiptResult::AlreadySettled,
        },
        HandoffEvent::ReadBySession { now: before },
        HandoffEvent::ReadBySession { now: after },
    ]
}

#[test]
fn the_declared_handover_table_matches_the_reducer() {
    let current = attempt(1);
    let cases = [
        DirectHandoff::Waiting,
        DirectHandoff::Writing { attempt: current },
        DirectHandoff::PendingPickup { attempt: current },
        DirectHandoff::NotKnown,
        DirectHandoff::NotSeen { reason: None },
        DirectHandoff::NotSeen {
            reason: Some(switchboard_machine_core_store::NotSeenReason::SessionClosed),
        },
        notice_refused(HandoffReceiptState::Owed),
        notice_refused(HandoffReceiptState::Recorded),
        seen(at(CUTOFF - 1)),
        DirectHandoff::Seen {
            completed_at: at(CUTOFF - 1),
            receipt: HandoffReceiptState::Recorded,
        },
    ]
    .into_iter()
    .flat_map(|phase| {
        let state = Handoff {
            expires_at: at(CUTOFF),
            phase,
        };
        events(current, attempt(2))
            .into_iter()
            .chain([
                HandoffEvent::WriteFinished {
                    attempt: current,
                    now: at(1),
                    outcome: NoticeWriteOutcome::SteerPendingPickup,
                },
                HandoffEvent::PickupConfirmed {
                    attempt: current,
                    completed_at: at(2),
                },
                HandoffEvent::PickupLost {
                    attempt: current,
                    reason: None,
                },
                HandoffEvent::PickupLost {
                    attempt: current,
                    reason: Some(switchboard_machine_core_store::NotSeenReason::SessionClosed),
                },
            ])
            .map(move |event| (state, event))
    });
    check_state_machine_transitions::<DirectHandoffMachine>(cases).unwrap();
}

#[test]
fn a_row_that_gets_no_further_notice_becomes_seen_only_when_its_session_reads_it() {
    // The session keeps the message for 60 days, so it may read it long after expiry.
    for phase in [
        DirectHandoff::NotKnown,
        DirectHandoff::NotSeen { reason: None },
        DirectHandoff::NotSeen {
            reason: Some(switchboard_machine_core_store::NotSeenReason::SessionClosed),
        },
    ] {
        let state = Handoff {
            expires_at: at(CUTOFF),
            phase,
        };
        for event in events(attempt(1), attempt(2)) {
            let moved = DirectHandoffMachine::transition(&state, event);
            if let HandoffEvent::ReadBySession { now } = event {
                let (read, effects) = moved.unwrap();
                assert_eq!(read.phase, seen(now));
                assert_eq!(effects, [HandoffEffect::WakeReceiptPump]);
            } else {
                assert!(moved.is_err(), "{phase:?} {event:?}");
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExpectedFailure {
    Inapplicable,
    Stale,
    TimeRejected(HandoffRefusal),
}

#[derive(Default)]
struct NoticeHistory {
    offered: Option<NoticeAttemptId>,
    expired_waiting: bool,
    closed_waiting: bool,
    cannot_offer_again: bool,
    confirmed_at: Option<Timestamp>,
    refused: bool,
    answered: Option<ReceiptResult>,
}

impl NoticeHistory {
    fn phase(&self) -> DirectHandoff {
        let receipt = match self.answered {
            None => HandoffReceiptState::Owed,
            Some(ReceiptResult::Recorded) => HandoffReceiptState::Recorded,
            Some(ReceiptResult::AlreadySettled) => HandoffReceiptState::Rejected {
                reason: HandoffReceiptRejection::AlreadySettled,
            },
            Some(ReceiptResult::NoSuchMessage) => HandoffReceiptState::Rejected {
                reason: HandoffReceiptRejection::NoSuchMessage,
            },
            Some(ReceiptResult::NotApplicable) => HandoffReceiptState::Rejected {
                reason: HandoffReceiptRejection::NotApplicable,
            },
        };
        if self.refused {
            return notice_refused(receipt);
        }
        if let Some(completed_at) = self.confirmed_at {
            return DirectHandoff::Seen {
                completed_at,
                receipt,
            };
        }
        if self.cannot_offer_again {
            return DirectHandoff::NotKnown;
        }
        if self.expired_waiting {
            return DirectHandoff::NotSeen { reason: None };
        }
        if self.closed_waiting {
            return DirectHandoff::NotSeen {
                reason: Some(switchboard_machine_core_store::NotSeenReason::SessionClosed),
            };
        }
        self.offered
            .map_or(DirectHandoff::Waiting, |attempt| DirectHandoff::Writing {
                attempt,
            })
    }

    fn apply(&mut self, event: HandoffEvent) -> Result<Vec<HandoffEffect>, ExpectedFailure> {
        let waiting = self.offered.is_none()
            && !self.closed_waiting
            && !self.expired_waiting
            && !self.cannot_offer_again
            && !self.refused;
        match event {
            HandoffEvent::PickupConfirmed { .. } | HandoffEvent::PickupLost { .. } => {
                return Err(ExpectedFailure::Inapplicable);
            }
            HandoffEvent::SessionClosed => {
                if !waiting {
                    return Err(ExpectedFailure::Inapplicable);
                }
                self.closed_waiting = true;
            }
            HandoffEvent::EligibleAtMark { attempt, now } => {
                if !waiting {
                    return Err(ExpectedFailure::Inapplicable);
                }
                if now.timestamp_millis() < CUTOFF {
                    self.offered = Some(attempt);
                    return Ok(vec![HandoffEffect::OfferClaimedNotice]);
                }
                self.expired_waiting = true;
            }
            HandoffEvent::Cutoff { now } => {
                if !waiting && self.offered.is_none() {
                    return Err(ExpectedFailure::Inapplicable);
                }
                if now.timestamp_millis() < CUTOFF {
                    return Err(ExpectedFailure::TimeRejected(
                        HandoffRefusal::CutoffNotReached,
                    ));
                }
                self.expired_waiting = waiting;
            }
            HandoffEvent::WriteFinished {
                attempt,
                outcome,
                now,
            } => {
                if self.offered != Some(attempt) {
                    return Err(ExpectedFailure::Stale);
                }
                match outcome {
                    NoticeWriteOutcome::SteerPendingPickup => {
                        return Err(ExpectedFailure::Inapplicable);
                    }
                    NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer)
                    | NoticeWriteOutcome::SteerRefused => {
                        self.offered = None;
                        self.refused = true;
                        return Ok(vec![HandoffEffect::WakeReceiptPump]);
                    }
                    NoticeWriteOutcome::DefinitelyNotWritten(_)
                    | NoticeWriteOutcome::SteerNotInjected => {
                        self.expired_waiting = now.timestamp_millis() >= CUTOFF;
                    }
                    NoticeWriteOutcome::NotKnown(_) => {
                        self.cannot_offer_again = true;
                    }
                    NoticeWriteOutcome::Written { taken_at } => {
                        if taken_at.timestamp_millis() >= CUTOFF {
                            return Err(ExpectedFailure::TimeRejected(
                                HandoffRefusal::TakeOutsideDeliveryWindow,
                            ));
                        }
                        self.offered = None;
                        self.cannot_offer_again = true;
                        self.confirmed_at = Some(taken_at);
                        return Ok(vec![HandoffEffect::WakeReceiptPump]);
                    }
                }
                self.offered = None;
            }
            HandoffEvent::RecoverWriting => {
                if self.offered.take().is_none() {
                    return Err(ExpectedFailure::Inapplicable);
                }
                self.cannot_offer_again = true;
            }
            HandoffEvent::ReadBySession { now } => {
                if self.offered.is_some() || self.refused || self.confirmed_at.is_some() {
                    return Err(ExpectedFailure::Inapplicable);
                }
                self.cannot_offer_again = true;
                self.confirmed_at = Some(now);
                return Ok(vec![HandoffEffect::WakeReceiptPump]);
            }
            HandoffEvent::ReceiptAnswered { result } => {
                let owes_receipt = self.refused || self.confirmed_at.is_some();
                if !owes_receipt || self.answered.is_some() {
                    return Err(ExpectedFailure::Inapplicable);
                }
                self.answered = Some(result);
            }
        }
        Ok(vec![])
    }
}

/// What the generated histories have to reach, so that a new event cannot starve an old one.
const REACHED: [(&str, &str); 17] = [
    ("Waiting", "SessionClosed"),
    ("ClosedNotSeen", "EligibleAtMark"),
    ("ClosedNotSeen", "ReadBySession"),
    ("Waiting", "EligibleAtMark"),
    ("Waiting", "Cutoff"),
    ("Waiting", "ReadBySession"),
    ("Writing", "Cutoff"),
    ("Writing", "WriteFinished"),
    ("Writing", "RecoverWriting"),
    ("Writing", "ReadBySession"),
    ("NotKnown", "ReadBySession"),
    ("NotSeen", "ReadBySession"),
    ("Seen", "ReadBySession"),
    ("Seen", "ReceiptAnswered"),
    ("NoticeRefused", "ReadBySession"),
    ("NoticeRefused", "ReceiptAnswered"),
    ("NotKnown", "EligibleAtMark"),
];

#[test]
fn generated_notice_histories_only_retry_proved_unsent_attempts() {
    let reached = std::sync::Mutex::new(std::collections::BTreeMap::new());
    hegel::Hegel::new(|case: hegel::TestCase| run_notice_history(&case, &reached))
        .settings(hegel::Settings::new().test_cases(1_000))
        .run();
    let reached = reached.into_inner().unwrap();
    for pair in REACHED {
        let count = reached.get(&pair).copied().unwrap_or(0);
        eprintln!("{pair:?}: {count}");
        assert!(count >= 5, "{pair:?} was reached {count} times");
    }
}

fn run_notice_history(
    case: &hegel::TestCase,
    reached: &std::sync::Mutex<std::collections::BTreeMap<(&'static str, &'static str), usize>>,
) {
    let mut state = Handoff {
        expires_at: at(CUTOFF),
        phase: DirectHandoff::Waiting,
    };
    let mut reference = NoticeHistory::default();
    let active = attempt(1);
    let stale = attempt(2);
    for _ in 0..case.draw(gs::integers::<u8>().min_value(8).max_value(45)) {
        let step = case.draw(gs::sampled_from(events(active, stale).to_vec()));
        let closed = reference.closed_waiting && reference.confirmed_at.is_none();
        let expected = reference.apply(step);
        let pair = (
            state.state_tag(),
            state_machine_core::EventTag::event_tag(&step),
        );
        {
            let mut counts = reached.lock().unwrap();
            *counts.entry(pair).or_default() += 1;
            if closed {
                *counts.entry(("ClosedNotSeen", pair.1)).or_default() += 1;
            }
        }
        let actual = DirectHandoffMachine::transition(&state, step)
            .map(|(next, effects)| {
                state = next;
                effects
            })
            .map_err(|error| match error {
                TransitionError::NotAllowed { .. } => ExpectedFailure::Inapplicable,
                TransitionError::Stale => ExpectedFailure::Stale,
                TransitionError::Domain(reason) => ExpectedFailure::TimeRejected(reason),
            });
        assert_eq!(actual, expected, "{state:?} after {step:?}");
        assert_eq!(state.phase, reference.phase(), "after {step:?}");
    }
}

#[test]
fn queued_notice_requires_matching_pickup_before_receipt() {
    let claim = attempt(1);
    let writing = Handoff {
        phase: DirectHandoff::Writing { attempt: claim },
        expires_at: at(CUTOFF),
    };
    let (pending, effects) = DirectHandoffMachine::transition(
        &writing,
        HandoffEvent::WriteFinished {
            attempt: claim,
            now: at(1),
            outcome: NoticeWriteOutcome::SteerPendingPickup,
        },
    )
    .unwrap();
    assert!(effects.is_empty());
    assert_eq!(
        pending.phase,
        DirectHandoff::PendingPickup { attempt: claim }
    );
    let apply = |event| DirectHandoffMachine::transition(&pending, event);
    assert_eq!(
        apply(HandoffEvent::PickupConfirmed {
            attempt: attempt(2),
            completed_at: at(2)
        }),
        Err(TransitionError::Stale)
    );
    for (event, phase) in [
        (HandoffEvent::RecoverWriting, DirectHandoff::NotKnown),
        (
            HandoffEvent::PickupLost {
                attempt: claim,
                reason: None,
            },
            DirectHandoff::Waiting,
        ),
    ] {
        let (next, effects) = apply(event).unwrap();
        assert_eq!(next.phase, phase);
        assert!(effects.is_empty());
    }
    let (next, effects) = apply(HandoffEvent::PickupConfirmed {
        attempt: claim,
        completed_at: at(2),
    })
    .unwrap();
    assert_eq!(next.phase, seen(at(2)));
    assert_eq!(effects, [HandoffEffect::WakeReceiptPump]);
}
