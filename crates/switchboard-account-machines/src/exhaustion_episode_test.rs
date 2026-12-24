use super::*;
use crate::test_support::campaign;
use ExhaustionEpisodeEvent as E;
use ExhaustionEpisodeMachine as Machine;
use ExhaustionEpisodeRefusal::{AlreadyBusy, EpisodeIdMismatch};
use ExhaustionEpisodeState as S;
use hegel::generators as gs;
use state_machine_core::{TransitionError::Domain, check_declared_transitions};

fn episode(at: i64) -> ExhaustionEpisode {
    ExhaustionEpisode {
        episode_id: ExhaustionEpisodeId::new_v7(at.unsigned_abs(), [3; 10]),
        opened_at_ms: at,
    }
}
fn close(ep: ExhaustionEpisode) -> E {
    E::BeginClose {
        episode_id: ep.episode_id,
    }
}

#[test]
fn declared_table_covers_both_close_rollbacks() {
    let a = episode(1);
    let b = episode(2);
    let events = [
        E::BeginOpen(b),
        E::ConfirmOpen,
        E::AbortOpen,
        close(a),
        close(b),
        E::ConfirmClose,
        E::AbortClose,
    ];
    let states = [
        S::Available,
        S::Opening(a),
        S::RetryOpening(a),
        S::Exhausted(a),
        S::ClosingFromExhausted(a),
        S::ClosingFromRetry(a),
    ];
    check_declared_transitions(
        states
            .into_iter()
            .flat_map(|state| events.map(|event| (state, event))),
        Machine::transitions(),
        |state, event| Machine::transition(state, event).ok().map(|v| v.0),
    )
    .unwrap();
    for prior in [S::Exhausted(a), S::RetryOpening(a)] {
        let pending = Machine::transition(&prior, close(a)).unwrap().0;
        assert_eq!(
            Machine::transition(&pending, E::AbortClose),
            Ok((prior, vec![]))
        );
    }
    assert_eq!(
        Machine::transition(&S::RetryOpening(a), E::BeginOpen(b)),
        Ok((S::Opening(a), vec![]))
    );
}
#[test]
fn busy_and_mismatched_requests_refuse_without_replacing_the_episode() {
    let a = episode(1);
    let b = episode(2);
    let refuse = |state: S, event: E, reason| {
        let before = state;
        assert_eq!(Machine::transition(&state, event), Err(Domain(reason)));
        assert_eq!(state, before);
    };
    for state in [
        S::Opening(a),
        S::ClosingFromExhausted(a),
        S::ClosingFromRetry(a),
    ] {
        refuse(state, E::BeginOpen(b), AlreadyBusy);
        refuse(state, close(a), AlreadyBusy);
        refuse(state, close(b), AlreadyBusy);
    }
    for state in [S::Exhausted(a), S::RetryOpening(a)] {
        refuse(state, close(b), EpisodeIdMismatch);
    }
}

// Model a delivery log independently. A close leaves the original receipt intact
// until confirmation, so cancellation only clears the outstanding operation.
#[derive(Default)]
struct DeliveryLog {
    first_attempt: Option<ExhaustionEpisode>,
    delivered: bool,
    pending: Option<Operation>,
}
enum Operation {
    Open,
    Close,
}
impl DeliveryLog {
    fn expected(&self) -> S {
        let Some(ep) = self.first_attempt else {
            return S::Available;
        };
        match self.pending {
            Some(Operation::Open) => S::Opening(ep),
            Some(Operation::Close) if self.delivered => S::ClosingFromExhausted(ep),
            Some(Operation::Close) => S::ClosingFromRetry(ep),
            None if self.delivered => S::Exhausted(ep),
            None => S::RetryOpening(ep),
        }
    }
}
#[test]
fn generated_delivery_histories_match_receipts_after_every_request() {
    campaign(
        &[
            "start",
            "retry",
            "open success",
            "open failure",
            "close exhausted",
            "close retry",
            "rollback exhausted",
            "rollback retry",
            "recover exhausted",
            "recover retry",
            "busy open",
            "busy close",
            "wrong exhausted",
            "wrong retry",
        ],
        |case, reach| {
            let mut log = DeliveryLog::default();
            let mut state = S::default();
            let start = case.draw(gs::integers::<i64>().min_value(1).max_value(1_000_000));
            for index in 0..32 {
                let proposal = episode(start + index);
                let choice = case.draw(gs::integers::<u8>().max_value(5));
                let (event, error) = match log.pending {
                    Some(_) if choice == 0 => {
                        reach.mark("busy open");
                        (E::BeginOpen(proposal), Some(AlreadyBusy))
                    }
                    Some(_) if choice == 1 => {
                        reach.mark("busy close");
                        (close(proposal), Some(AlreadyBusy))
                    }
                    Some(Operation::Open) => {
                        log.pending = None;
                        log.delivered = choice % 2 == 0;
                        if log.delivered {
                            reach.mark("open success");
                            (E::ConfirmOpen, None)
                        } else {
                            reach.mark("open failure");
                            (E::AbortOpen, None)
                        }
                    }
                    Some(Operation::Close) => {
                        log.pending = None;
                        if choice % 2 == 0 {
                            reach.mark(if log.delivered {
                                "recover exhausted"
                            } else {
                                "recover retry"
                            });
                            log = DeliveryLog::default();
                            (E::ConfirmClose, None)
                        } else {
                            reach.mark(if log.delivered {
                                "rollback exhausted"
                            } else {
                                "rollback retry"
                            });
                            (E::AbortClose, None)
                        }
                    }
                    None => {
                        if let Some(first) = log.first_attempt
                            && (log.delivered || choice >= 2)
                        {
                            if choice == 5 {
                                reach.mark(if log.delivered {
                                    "wrong exhausted"
                                } else {
                                    "wrong retry"
                                });
                                (close(proposal), Some(EpisodeIdMismatch))
                            } else {
                                reach.mark(if log.delivered {
                                    "close exhausted"
                                } else {
                                    "close retry"
                                });
                                log.pending = Some(Operation::Close);
                                (close(first), None)
                            }
                        } else {
                            reach.mark(if log.first_attempt.is_some() {
                                "retry"
                            } else {
                                "start"
                            });
                            log.first_attempt.get_or_insert(proposal);
                            log.pending = Some(Operation::Open);
                            (E::BeginOpen(proposal), None)
                        }
                    }
                };
                let result = Machine::transition(&state, event);
                if let Some(reason) = error {
                    assert_eq!(result, Err(Domain(reason)));
                } else {
                    let (next, effects) = result.unwrap();
                    assert!(effects.is_empty());
                    state = next;
                }
                assert_eq!(state, log.expected());
            }
        },
    );
}
