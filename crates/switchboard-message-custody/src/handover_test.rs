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
        HandoffEvent::ReadAcknowledged {
            completed_at: at(30),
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

fn events(active: NoticeAttemptId, stale: NoticeAttemptId) -> [HandoffEvent; 19] {
    let before = at(CUTOFF - 1);
    let cutoff = at(CUTOFF);
    let after = at(CUTOFF + 1);
    let written = NoticeWriteOutcome::Written { taken_at: before };
    let missed = NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::RejectedBeforeTake);
    [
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
        HandoffEvent::ReadAcknowledged {
            completed_at: after,
        },
        HandoffEvent::ReceiptAnswered {
            result: ReceiptResult::Recorded,
        },
        HandoffEvent::ReceiptAnswered {
            result: ReceiptResult::AlreadySettled,
        },
    ]
}

#[test]
fn the_declared_handover_table_matches_the_reducer() {
    let current = attempt(1);
    let cases = [
        DirectHandoff::Waiting,
        DirectHandoff::Writing { attempt: current },
        DirectHandoff::NotKnown,
        DirectHandoff::NotSeen,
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
            .map(move |event| (state, event))
    });
    check_state_machine_transitions::<DirectHandoffMachine>(cases).unwrap();
}

#[test]
fn acknowledging_a_waiting_read_is_not_seen_and_the_notice_is_still_offered() {
    let completed_at = at(CUTOFF - 1);
    let state = Handoff {
        expires_at: at(CUTOFF),
        phase: DirectHandoff::Waiting,
    };
    let acknowledgment = HandoffEvent::ReadAcknowledged { completed_at };
    assert!(matches!(
        DirectHandoffMachine::transition(&state, acknowledgment),
        Err(TransitionError::NotAllowed { .. })
    ));
    assert_eq!(
        DirectHandoffMachine::transition(
            &state,
            HandoffEvent::EligibleAtMark {
                attempt: attempt(1),
                now: completed_at
            }
        ),
        Ok((
            Handoff {
                phase: DirectHandoff::Writing {
                    attempt: attempt(1)
                },
                ..state
            },
            vec![HandoffEffect::OfferClaimedNotice]
        ))
    );
    let missed = Handoff {
        phase: DirectHandoff::NotSeen,
        ..state
    };
    assert!(matches!(
        DirectHandoffMachine::transition(&missed, acknowledgment),
        Err(TransitionError::NotAllowed { .. })
    ));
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
            return DirectHandoff::NotSeen;
        }
        self.offered
            .map_or(DirectHandoff::Waiting, |attempt| DirectHandoff::Writing {
                attempt,
            })
    }

    fn apply(&mut self, event: HandoffEvent) -> Result<Vec<HandoffEffect>, ExpectedFailure> {
        let waiting = self.offered.is_none()
            && !self.expired_waiting
            && !self.cannot_offer_again
            && !self.refused;
        match event {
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
                    NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer) => {
                        self.offered = None;
                        self.refused = true;
                        return Ok(vec![HandoffEffect::WakeReceiptPump]);
                    }
                    NoticeWriteOutcome::DefinitelyNotWritten(_)
                    | NoticeWriteOutcome::SteerNotInjected => {
                        self.expired_waiting = now.timestamp_millis() >= CUTOFF;
                    }
                    NoticeWriteOutcome::SteerRefused => {
                        self.expired_waiting = true;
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
            HandoffEvent::ReadAcknowledged { completed_at } => {
                if !matches!(self.phase(), DirectHandoff::NotKnown) {
                    return Err(ExpectedFailure::Inapplicable);
                }
                self.cannot_offer_again = true;
                self.confirmed_at = Some(completed_at);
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

#[hegel::test(test_cases = 250)]
fn generated_notice_histories_only_retry_proved_unsent_attempts(case: hegel::TestCase) {
    let mut state = Handoff {
        expires_at: at(CUTOFF),
        phase: DirectHandoff::Waiting,
    };
    let mut reference = NoticeHistory::default();
    let active = attempt(1);
    let stale = attempt(2);
    for _ in 0..case.draw(gs::integers::<u8>().min_value(8).max_value(45)) {
        let step = case.draw(gs::sampled_from(events(active, stale).to_vec()));
        let expected = reference.apply(step);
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
