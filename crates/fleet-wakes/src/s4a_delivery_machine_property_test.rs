//! Hegel properties over arbitrary delivery event sequences: one retry, stale-attempt fencing
//! for outcomes and reconciliation alike, discard after pause, and kept uncertainty.
use super::tests::{accepted, approve, delivery, gone, not_connected};
use super::*;
use crate::s4a_test_fixtures::{as_session, at, owner};
use hegel::generators as gs;

const NOW: &str = "2026-12-02T10:07:00Z";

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

fn marked(state: &DeliveryState) -> bool {
    match state {
        DeliveryState::Dispatching {
            discard_on_failure, ..
        }
        | DeliveryState::Uncertain {
            discard_on_failure, ..
        } => *discard_on_failure,
        DeliveryState::Pending { .. }
        | DeliveryState::Retryable { .. }
        | DeliveryState::Accepted { .. }
        | DeliveryState::Failed { .. }
        | DeliveryState::Retired { .. }
        | DeliveryState::Discarded { .. } => false,
    }
}

fn retried_or_failed(state: &DeliveryState) -> bool {
    match state {
        DeliveryState::Pending { .. }
        | DeliveryState::Retryable { .. }
        | DeliveryState::Retired { .. }
        | DeliveryState::Failed { .. } => true,
        DeliveryState::Dispatching { .. }
        | DeliveryState::Accepted { .. }
        | DeliveryState::Uncertain { .. }
        | DeliveryState::Discarded { .. } => false,
    }
}

/// The attempt a state is about: the one in flight, waiting, retired or uncertain.
fn attempt_of(state: &DeliveryState) -> Option<u32> {
    match state {
        DeliveryState::Pending { next_attempt } => Some(*next_attempt),
        DeliveryState::Dispatching { attempt, .. }
        | DeliveryState::Retryable { attempt, .. }
        | DeliveryState::Retired { attempt, .. }
        | DeliveryState::Uncertain { attempt, .. } => Some(*attempt),
        DeliveryState::Accepted { .. }
        | DeliveryState::Failed { .. }
        | DeliveryState::Discarded { .. } => None,
    }
}

#[hegel::test]
fn delivery_sequences_retry_once_fence_stale_attempts_and_keep_uncertainty(case: hegel::TestCase) {
    let mut current = delivery(DeliveryState::Pending { next_attempt: 1 });
    let mut ever_marked = false;
    let mut now = at(NOW);
    for step in 0..case.draw(gs::integers::<u64>().min_value(1).max_value(60)) {
        now +=
            chrono::Duration::seconds(case.draw(gs::integers::<i64>().min_value(0).max_value(600)));
        let current_attempt = attempt_of(&current.state).unwrap_or(1);
        // Mostly the attempt in flight, sometimes the one before or after it.
        let attempt = match case.draw(gs::integers::<u8>().max_value(3)) {
            0 => current_attempt.saturating_sub(1).max(1),
            1 => current_attempt + 1,
            _ => current_attempt,
        };
        let event = match case.draw(gs::integers::<u8>().max_value(7)) {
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
            6 => DeliveryEvent::AdminRetry(approve(drawn_caller(
                case.draw(gs::integers::<u8>().max_value(2)),
            ))),
            _ => DeliveryEvent::AdminDiscard(drawn_caller(
                case.draw(gs::integers::<u8>().max_value(2)),
            )),
        };
        let tag = event.event_tag();
        let fenced =
            matches_attempt(&event).is_some_and(|named| Some(named) != attempt_of(&current.state));
        let before = current.state.clone();
        let Ok((next, effects)) = central_engine_test_support::checked_step::<WakeDeliveryMachine>(
            &current,
            event,
            now,
            step * 8,
        ) else {
            continue;
        };
        assert!(
            !fenced,
            "evidence about another attempt never moves the delivery: {before:?} -> {:?}",
            next.state
        );
        match &next.state {
            DeliveryState::Retryable {
                attempt,
                next_retry_at,
            } => {
                assert_eq!(*attempt, 1, "only the first attempt is retried");
                assert!(*next_retry_at > now);
                assert!(central_engine_model::on_five_minute_grid(*next_retry_at));
            }
            DeliveryState::Retired { attempt, .. } => {
                assert!(*attempt >= 2, "retire after the retry")
            }
            DeliveryState::Discarded {
                possibly_delivered: true,
            } => {
                assert_eq!(before.wake_view(), DeliveryView::Uncertain);
                assert_eq!(
                    next.state.wake_view(),
                    DeliveryView::DiscardedPossiblyDelivered,
                    "the wake keeps that the session may have it"
                );
            }
            DeliveryState::Pending { .. }
            | DeliveryState::Dispatching { .. }
            | DeliveryState::Accepted { .. }
            | DeliveryState::Failed { .. }
            | DeliveryState::Uncertain { .. }
            | DeliveryState::Discarded {
                possibly_delivered: false,
            } => {}
        }
        if ever_marked {
            assert!(
                !retried_or_failed(&next.state),
                "a marked delivery is never retried: {before:?} -> {:?}",
                next.state
            );
            assert!(
                marked(&next.state) || next.is_terminal(),
                "the mark is never cleared"
            );
        }
        if before.wake_view() == DeliveryView::Uncertain
            && next.state.wake_view() != DeliveryView::Uncertain
        {
            assert!(
                ["reconciled", "discarded_by"].contains(&tag),
                "uncertainty never resolves itself"
            );
        }
        assert_eq!(effects.is_empty(), tag != "dispatched");
        ever_marked |= marked(&next.state);
        current = next;
    }
}

/// The attempt an outcome or reconciliation names; other events name none.
fn matches_attempt(event: &DeliveryEvent) -> Option<u32> {
    match event {
        DeliveryEvent::Outcome { attempt, .. } | DeliveryEvent::Reconciled { attempt, .. } => {
            Some(*attempt)
        }
        DeliveryEvent::Dispatched { .. }
        | DeliveryEvent::WakePausedOrCancelled
        | DeliveryEvent::RetryDue
        | DeliveryEvent::DiscardedBy(_)
        | DeliveryEvent::AdminRetry(_)
        | DeliveryEvent::AdminDiscard(_) => None,
    }
}
