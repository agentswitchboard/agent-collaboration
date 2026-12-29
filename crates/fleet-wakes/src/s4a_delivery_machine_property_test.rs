//! Hegel properties over arbitrary delivery event sequences: one retry, stale-attempt fencing
//! for outcomes and reconciliation alike, discard after pause, and kept uncertainty.
use super::tests::{accepted, approve, delivery, gone, not_connected};
use super::*;
use crate::s4a_test_fixtures::{as_session, at, handoff, owner};
use central_engine_test_support::{checked_step, reach::ReachTracker};
use hegel::generators as gs;

const NOW: &str = "2026-12-02T10:07:00Z";

#[test]
fn uncertain_first_attempt_reconciles_then_retries_once_and_retires() {
    let now = at(NOW);
    let retry_at = at("2026-12-02T10:10:00Z");
    let pending = delivery(DeliveryState::Pending { next_attempt: 1 });
    let stale_attempt = Err(TransitionError::Domain(WakeRefusal::StaleAttempt));
    let (dispatching, effects) = checked_step::<WakeDeliveryMachine>(
        &pending,
        DeliveryEvent::Dispatched { attempt: 1 },
        now,
        0,
    )
    .unwrap();
    assert_eq!(
        dispatching.state,
        DeliveryState::Dispatching {
            attempt: 1,
            discard_on_failure: false
        }
    );
    assert_eq!(
        effects,
        [DeliveryEffect::SubmitHandoff {
            attempt: 1,
            request: handoff()
        }]
    );

    assert_eq!(
        checked_step::<WakeDeliveryMachine>(
            &dispatching,
            DeliveryEvent::Outcome {
                attempt: 2,
                outcome: not_connected()
            },
            now,
            0,
        ),
        stale_attempt,
    );
    let (uncertain, effects) = checked_step::<WakeDeliveryMachine>(
        &dispatching,
        DeliveryEvent::Outcome {
            attempt: 1,
            outcome: HandoffOutcome::Uncertain,
        },
        now,
        0,
    )
    .unwrap();
    assert_eq!(
        uncertain.state,
        DeliveryState::Uncertain {
            attempt: 1,
            discard_on_failure: false
        }
    );
    assert!(effects.is_empty());

    assert_eq!(
        checked_step::<WakeDeliveryMachine>(
            &uncertain,
            DeliveryEvent::Reconciled {
                attempt: 2,
                outcome: not_connected()
            },
            now,
            0,
        ),
        stale_attempt,
    );
    let (retryable, effects) = checked_step::<WakeDeliveryMachine>(
        &uncertain,
        DeliveryEvent::Reconciled {
            attempt: 1,
            outcome: not_connected(),
        },
        now,
        0,
    )
    .unwrap();
    assert_eq!(
        retryable.state,
        DeliveryState::Retryable {
            attempt: 1,
            next_retry_at: retry_at
        }
    );
    assert!(effects.is_empty());

    let (retry, effects) =
        checked_step::<WakeDeliveryMachine>(&retryable, DeliveryEvent::RetryDue, retry_at, 0)
            .unwrap();
    assert_eq!(retry.state, DeliveryState::Pending { next_attempt: 2 });
    assert!(effects.is_empty());
    let (redispatched, effects) = checked_step::<WakeDeliveryMachine>(
        &retry,
        DeliveryEvent::Dispatched { attempt: 2 },
        retry_at,
        0,
    )
    .unwrap();
    assert_eq!(
        redispatched.state,
        DeliveryState::Dispatching {
            attempt: 2,
            discard_on_failure: false
        }
    );
    assert_eq!(
        effects,
        [DeliveryEffect::SubmitHandoff {
            attempt: 2,
            request: handoff()
        }]
    );
    let (retired, effects) = checked_step::<WakeDeliveryMachine>(
        &redispatched,
        DeliveryEvent::Outcome {
            attempt: 2,
            outcome: not_connected(),
        },
        retry_at,
        0,
    )
    .unwrap();
    assert_eq!(
        retired.state,
        DeliveryState::Retired {
            attempt: 2,
            reason: TemporaryFailure::MachineNotConnected
        }
    );
    assert!(effects.is_empty());
}

fn drawn_outcome(index: u8) -> HandoffOutcome {
    match index {
        0 => accepted(),
        1 => not_connected(),
        2 => gone(),
        _ => HandoffOutcome::Uncertain,
    }
}

fn drawn_caller(index: u8) -> WakeCaller {
    match index {
        0 => as_session("creator"),
        1 => as_session("target"),
        _ => owner(),
    }
}

fn expected_delivery(
    current: &WakeDelivery,
    event: &DeliveryEvent,
    now: EngineTime,
) -> Result<(DeliveryState, &'static str), TransitionError<WakeRefusal>> {
    let stale_attempt = TransitionError::Domain(WakeRefusal::StaleAttempt);
    let unauthorized = TransitionError::Domain(WakeRefusal::NotAuthorized);
    let discarded = |possibly_delivered| DeliveryState::Discarded { possibly_delivered };
    match event {
        DeliveryEvent::Dispatched { attempt } => {
            if let DeliveryState::Pending { next_attempt } = current.state {
                if *attempt != next_attempt {
                    return Err(stale_attempt);
                }
                return Ok((
                    DeliveryState::Dispatching {
                        attempt: *attempt,
                        discard_on_failure: false,
                    },
                    "dispatch",
                ));
            }
        }
        DeliveryEvent::Outcome { attempt, outcome }
        | DeliveryEvent::Reconciled { attempt, outcome } => {
            let discard_on_failure = match (&current.state, event) {
                (
                    DeliveryState::Dispatching {
                        attempt: active,
                        discard_on_failure,
                    },
                    DeliveryEvent::Outcome { .. },
                )
                | (
                    DeliveryState::Uncertain {
                        attempt: active,
                        discard_on_failure,
                    },
                    DeliveryEvent::Reconciled { .. },
                ) if active == attempt => *discard_on_failure,
                _ => return Err(stale_attempt),
            };
            return Ok(match outcome {
                HandoffOutcome::Accepted { receipt } => (
                    DeliveryState::Accepted {
                        receipt: receipt.clone(),
                    },
                    "accepted",
                ),
                HandoffOutcome::Uncertain => (
                    DeliveryState::Uncertain {
                        attempt: *attempt,
                        discard_on_failure,
                    },
                    "uncertain",
                ),
                HandoffOutcome::KnownNotSubmitted { .. }
                | HandoffOutcome::PermanentFailure { .. }
                    if discard_on_failure =>
                {
                    (discarded(false), "discarded after pause")
                }
                HandoffOutcome::KnownNotSubmitted { .. } if *attempt == 1 => {
                    let seconds = 300 - now.timestamp().rem_euclid(300);
                    let mark = now + chrono::Duration::seconds(seconds);
                    (
                        DeliveryState::Retryable {
                            attempt: *attempt,
                            next_retry_at: mark,
                        },
                        "retryable",
                    )
                }
                HandoffOutcome::KnownNotSubmitted { reason } => (
                    DeliveryState::Retired {
                        attempt: *attempt,
                        reason: *reason,
                    },
                    "retired",
                ),
                HandoffOutcome::PermanentFailure { reason } => {
                    (DeliveryState::Failed { reason: *reason }, "failed")
                }
            });
        }
        DeliveryEvent::WakePausedOrCancelled => match current.state {
            DeliveryState::Dispatching { attempt, .. } => {
                return Ok((
                    DeliveryState::Dispatching {
                        attempt,
                        discard_on_failure: true,
                    },
                    "marked discard on failure",
                ));
            }
            DeliveryState::Uncertain { attempt, .. } => {
                return Ok((
                    DeliveryState::Uncertain {
                        attempt,
                        discard_on_failure: true,
                    },
                    "marked discard on failure",
                ));
            }
            DeliveryState::Pending { .. } | DeliveryState::Retryable { .. } => {
                return Ok((discarded(false), "discarded before handoff"));
            }
            DeliveryState::Accepted { .. }
            | DeliveryState::Failed { .. }
            | DeliveryState::Discarded { .. } => return Err(TransitionError::Stale),
            DeliveryState::Retired { .. } => {}
        },
        DeliveryEvent::RetryDue => {
            if let DeliveryState::Retryable {
                attempt,
                next_retry_at,
            } = current.state
            {
                if now < next_retry_at {
                    return Err(TransitionError::Stale);
                }
                return Ok((
                    DeliveryState::Pending {
                        next_attempt: attempt + 1,
                    },
                    "retry due",
                ));
            }
        }
        DeliveryEvent::DiscardedBy(by) => {
            if matches!(current.state, DeliveryState::Uncertain { .. }) {
                if !matches!(by, WakeCaller::Owner { .. }) && *by != as_session("creator") {
                    return Err(unauthorized);
                }
                return Ok((discarded(true), "discarded possibly delivered"));
            }
        }
        DeliveryEvent::AdminRetry(approval) => {
            if let DeliveryState::Retired { attempt, .. } = current.state {
                if !matches!(approval.by, WakeCaller::Owner { .. })
                    && approval.by != as_session("creator")
                {
                    return Err(unauthorized);
                }
                if approval.delivery_id != current.delivery_id {
                    return Err(TransitionError::Domain(WakeRefusal::DeliverySuperseded));
                }
                return Ok((
                    DeliveryState::Pending {
                        next_attempt: attempt + 1,
                    },
                    "admin retry",
                ));
            }
        }
        DeliveryEvent::AdminDiscard(by) => {
            if matches!(current.state, DeliveryState::Retired { .. }) {
                if !matches!(by, WakeCaller::Owner { .. }) && *by != as_session("creator") {
                    return Err(unauthorized);
                }
                return Ok((discarded(false), "admin discard"));
            }
        }
    }
    Err(TransitionError::NotAllowed {
        state: current.state_tag(),
        event: event.event_tag(),
    })
}

#[test]
fn delivery_sequences_retry_once_fence_stale_attempts_and_keep_uncertainty() {
    let mut reach = ReachTracker::new(&[
        "dispatch",
        "accepted",
        "failed",
        "uncertain",
        "retryable",
        "retry due",
        "retired",
        "marked discard on failure",
        "discarded possibly delivered",
        "discarded after pause",
        "discarded before handoff",
        "admin retry",
        "admin discard",
        "stale attempt refused",
        "unauthorized refused",
        "stale refused",
        "not allowed refused",
    ]);
    hegel::Hegel::new(|case| {
        // Draw a history from each checkpoint. Starting a history from a stored retry or
        // retirement does not count as reaching that outcome.
        for start in [
            DeliveryHistoryStart::FirstHandoff,
            DeliveryHistoryStart::RetryHandoff,
            DeliveryHistoryStart::WaitingForRetry,
            DeliveryHistoryStart::Retired,
        ] {
            delivery_history(&case, &mut reach, start);
        }
    })
    .run();
    reach.assert_all_reached();
}

enum DeliveryHistoryStart {
    FirstHandoff,
    RetryHandoff,
    WaitingForRetry,
    Retired,
}

fn delivery_history(case: &hegel::TestCase, reach: &mut ReachTracker, start: DeliveryHistoryStart) {
    let drawn_attempt = || case.draw(gs::integers::<u32>().min_value(2).max_value(5));
    let mut current = delivery(match start {
        DeliveryHistoryStart::FirstHandoff => DeliveryState::Pending { next_attempt: 1 },
        DeliveryHistoryStart::RetryHandoff => DeliveryState::Pending {
            next_attempt: drawn_attempt(),
        },
        DeliveryHistoryStart::WaitingForRetry => DeliveryState::Retryable {
            attempt: 1,
            next_retry_at: at("2026-12-02T10:10:00Z")
                + chrono::Duration::minutes(
                    5 * case.draw(gs::integers::<i64>().min_value(0).max_value(2)),
                ),
        },
        DeliveryHistoryStart::Retired => DeliveryState::Retired {
            attempt: drawn_attempt(),
            reason: TemporaryFailure::MachineNotConnected,
        },
    });
    let mut now = if let DeliveryState::Retryable { next_retry_at, .. } = current.state {
        next_retry_at - chrono::Duration::minutes(3)
    } else {
        at(NOW)
    };
    for step in 0..case.draw(gs::integers::<u64>().min_value(1).max_value(60)) {
        now +=
            chrono::Duration::seconds(case.draw(gs::integers::<i64>().min_value(0).max_value(600)));
        let current_attempt = match current.state {
            DeliveryState::Pending { next_attempt } => next_attempt,
            DeliveryState::Dispatching { attempt, .. }
            | DeliveryState::Uncertain { attempt, .. } => attempt,
            DeliveryState::Retryable { .. }
            | DeliveryState::Accepted { .. }
            | DeliveryState::Failed { .. }
            | DeliveryState::Retired { .. }
            | DeliveryState::Discarded { .. } => 1,
        };
        let faithful = case.draw(gs::integers::<u8>().max_value(3)) != 0;
        let attempt = if faithful || case.draw(gs::booleans()) {
            current_attempt
        } else {
            current_attempt + 1
        };
        let kind = if faithful {
            match current.state {
                DeliveryState::Pending { .. } => {
                    if case.draw(gs::integers::<u8>().max_value(3)) == 3 {
                        2
                    } else {
                        0
                    }
                }
                DeliveryState::Dispatching { .. } => {
                    1 + u8::from(case.draw(gs::integers::<u8>().max_value(3)) == 3)
                }
                DeliveryState::Retryable { .. } => 3,
                DeliveryState::Uncertain { .. } => 4 + case.draw(gs::integers::<u8>().max_value(1)),
                DeliveryState::Retired { .. } => 6 + case.draw(gs::integers::<u8>().max_value(1)),
                DeliveryState::Accepted { .. }
                | DeliveryState::Failed { .. }
                | DeliveryState::Discarded { .. } => case.draw(gs::integers::<u8>().max_value(7)),
            }
        } else {
            case.draw(gs::integers::<u8>().max_value(7))
        };
        let caller = |case: &hegel::TestCase| {
            if faithful && case.draw(gs::booleans()) {
                owner()
            } else {
                drawn_caller(case.draw(gs::integers::<u8>().max_value(2)))
            }
        };
        let event = match kind {
            0 => DeliveryEvent::Dispatched { attempt },
            1 => DeliveryEvent::Outcome {
                attempt,
                outcome: drawn_outcome(case.draw(gs::integers::<u8>().max_value(3))),
            },
            2 => DeliveryEvent::WakePausedOrCancelled,
            3 => DeliveryEvent::RetryDue,
            4 => DeliveryEvent::Reconciled {
                attempt,
                outcome: drawn_outcome(case.draw(gs::integers::<u8>().max_value(3))),
            },
            5 => DeliveryEvent::DiscardedBy(drawn_caller(
                case.draw(gs::integers::<u8>().max_value(2)),
            )),
            6 => DeliveryEvent::AdminRetry(approve(caller(case))),
            _ => DeliveryEvent::AdminDiscard(caller(case)),
        };
        let expected = expected_delivery(&current, &event, now);
        let result = checked_step::<WakeDeliveryMachine>(&current, event.clone(), now, step * 8);
        match expected {
            Ok((state, label)) => {
                let effects = match event {
                    DeliveryEvent::Dispatched { attempt } => vec![DeliveryEffect::SubmitHandoff {
                        attempt,
                        request: handoff(),
                    }],
                    DeliveryEvent::Outcome { .. }
                    | DeliveryEvent::WakePausedOrCancelled
                    | DeliveryEvent::RetryDue
                    | DeliveryEvent::Reconciled { .. }
                    | DeliveryEvent::DiscardedBy(_)
                    | DeliveryEvent::AdminRetry(_)
                    | DeliveryEvent::AdminDiscard(_) => vec![],
                };
                let expected = WakeDelivery {
                    state,
                    ..current.clone()
                };
                assert_eq!(result, Ok((expected.clone(), effects)), "{event:?}");
                current = expected;
                reach.mark(label);
            }
            Err(expected) => {
                assert_eq!(result, Err(expected.clone()), "{event:?}");
                let label = match expected {
                    TransitionError::Domain(WakeRefusal::StaleAttempt) => "stale attempt refused",
                    TransitionError::Domain(WakeRefusal::NotAuthorized) => "unauthorized refused",
                    TransitionError::Stale => "stale refused",
                    TransitionError::NotAllowed { .. } => "not allowed refused",
                    TransitionError::Domain(other) => {
                        panic!("unexpected fixture refusal: {other:?}")
                    }
                };
                reach.mark(label);
            }
        }
    }
}
