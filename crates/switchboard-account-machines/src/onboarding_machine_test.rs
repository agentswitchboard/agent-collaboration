use super::*;
use crate::test_support::{campaign, check_table};
use CeremonyAction as A;
use CeremonyState as S;
use OnboardingCeremonyMachine as Machine;
use hegel::generators as gs;

#[test]
fn table_covers_all_actions_at_and_before_expiry() {
    let ceremony_id = CeremonyId::new_v7(1, [1; 10]);
    let expires_at_ms = 50;
    let events = [
        A::Start { expires_at_ms },
        A::Submit,
        A::Verified,
        A::Saved,
        A::Cancel,
        A::Fail,
        A::CheckDeadline,
    ]
    .into_iter()
    .flat_map(|action| {
        [49, 50].map(|now_ms| CeremonyEvent {
            ceremony_id,
            now_ms,
            action,
        })
    })
    .collect::<Vec<_>>();
    check_table::<Machine>(
        &[
            S::Idle,
            S::AwaitingUserAction {
                ceremony_id,
                expires_at_ms,
            },
            S::Verifying { ceremony_id },
            S::Saving { ceremony_id },
            S::Completed,
            S::Cancelled,
            S::Failed,
            S::Expired,
        ],
        &events,
    );
}

#[test]
fn ceremony_histories_fence_identity_single_flight_and_deadlines() {
    campaign(
        &[
            "idle",
            "awaiting",
            "verifying",
            "saving",
            "save_failed",
            "failed",
            "completed",
            "cancelled",
            "expired",
            "busy",
            "wrong_id",
            "terminal",
            "cancel_wait",
            "cancel_verify",
            "at_deadline",
            "late",
            "early",
        ],
        |case, reach| {
            let now = case.draw(gs::integers::<i64>().min_value(0).max_value(1_000_000));
            let expires_at_ms = now + case.draw(gs::integers::<i64>().min_value(2).max_value(500));
            let ceremony_id = CeremonyId::new_v7(2, [case.draw(gs::integers::<u8>()); 10]);
            let event = |action, now_ms| CeremonyEvent {
                ceremony_id,
                action,
                now_ms,
            };
            let start = event(A::Start { expires_at_ms }, now);
            let mut state = Machine::transition(&S::Idle, start).unwrap().0;
            assert_eq!(
                state,
                S::AwaitingUserAction {
                    ceremony_id,
                    expires_at_ms
                }
            );
            reach.mark("idle");
            reach.mark("awaiting");
            let verify = case.draw(gs::booleans());
            if verify {
                state = Machine::transition(&state, event(A::Submit, now + 1))
                    .unwrap()
                    .0;
                assert_eq!(state, S::Verifying { ceremony_id });
                reach.mark("verifying");
            }
            assert!(matches!(
                Machine::transition(&state, event(A::CheckDeadline, expires_at_ms - 1)),
                Err(TransitionError::NotAllowed { .. })
            ));
            reach.mark("early");
            let expired = Machine::transition(&state, event(A::CheckDeadline, expires_at_ms));
            if verify {
                assert!(matches!(expired, Err(TransitionError::NotAllowed { .. })));
            } else {
                assert_eq!(expired, Ok((S::Expired, vec![])));
            }
            reach.mark("at_deadline");
            let other = CeremonyId::new_v7(3, [0; 10]);
            assert!(matches!(
                Machine::transition(
                    &state,
                    CeremonyEvent {
                        ceremony_id: other,
                        ..start
                    }
                ),
                Err(TransitionError::NotAllowed { .. })
            ));
            reach.mark("busy");
            assert_eq!(
                Machine::transition(
                    &state,
                    CeremonyEvent {
                        ceremony_id: other,
                        ..event(A::Cancel, now + 1)
                    }
                ),
                Err(TransitionError::Stale)
            );
            reach.mark("wrong_id");
            let (action, expected) = match case.draw(gs::integers::<u8>().max_value(2)) {
                0 => (A::Cancel, S::Cancelled),
                1 if verify => (A::Verified, S::Saving { ceremony_id }),
                _ => (A::Fail, S::Failed),
            };
            let offset = case.draw(gs::integers::<i64>().min_value(-1).max_value(1));
            let terminal = Machine::transition(&state, event(action, expires_at_ms + offset))
                .unwrap()
                .0;
            assert_eq!(
                terminal,
                if !verify && offset >= 0 {
                    S::Expired
                } else {
                    expected
                }
            );
            let terminal = if let S::Saving { .. } = terminal {
                reach.mark("saving");
                for action in [
                    A::Cancel,
                    A::CheckDeadline,
                    A::Submit,
                    A::Verified,
                    start.action,
                ] {
                    assert!(matches!(
                        Machine::transition(&terminal, event(action, expires_at_ms)),
                        Err(TransitionError::NotAllowed { .. })
                    ));
                }
                assert_eq!(
                    Machine::transition(
                        &terminal,
                        CeremonyEvent {
                            ceremony_id: other,
                            ..event(A::Saved, expires_at_ms)
                        }
                    ),
                    Err(TransitionError::Stale)
                );
                let (action, expected) = if case.draw(gs::booleans()) {
                    (A::Saved, S::Completed)
                } else {
                    reach.mark("save_failed");
                    (A::Fail, S::Failed)
                };
                let result = Machine::transition(&terminal, event(action, expires_at_ms + 1))
                    .unwrap()
                    .0;
                assert_eq!(result, expected);
                result
            } else {
                terminal
            };
            assert!(terminal.is_terminal());
            if offset > 0 {
                reach.mark("late");
            }
            reach.mark(terminal.state_tag());
            if terminal == S::Cancelled {
                reach.mark(if verify {
                    "cancel_verify"
                } else {
                    "cancel_wait"
                });
            }
            assert_eq!(
                Machine::transition(&terminal, start),
                Err(TransitionError::Stale)
            );
            reach.mark("terminal");
        },
    );
}
