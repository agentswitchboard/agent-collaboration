use super::*;
use crate::test_support::{campaign, check_table};
use ProfileRuntimeLifecycleMachine as Machine;
use RuntimeEvent as E;
use RuntimeState as S;
use hegel::generators as gs;

#[test]
fn table_covers_every_runtime_event() {
    let epoch = DoorEpoch::initial();
    check_table::<Machine>(
        &[
            S::initial(),
            S::Starting { epoch },
            S::Ready { epoch },
            S::Stopping { epoch },
            S::Unhealthy {
                last_epoch: epoch,
                backoff_until_ms: 1,
            },
        ],
        &[
            E::Spawn { now_ms: 0 },
            E::Spawn { now_ms: 1 },
            E::Started { epoch },
            E::Stop { epoch },
            E::Stopped { epoch },
            E::Crash {
                epoch,
                backoff_until_ms: 1,
            },
        ],
    );
}

#[test]
fn repeated_restarts_never_revive_a_handle() {
    campaign(
        &[
            "stopped",
            "starting",
            "ready",
            "unhealthy",
            "stopping",
            "stale",
            "backoff",
            "busy",
            "exhausted",
            "crash_restart",
            "clean_restart",
        ],
        |case, reach| {
            let mut state = S::initial();
            let mut now_ms = 0;
            let mut crashed = None;
            for generation in 1..=case.draw(gs::integers::<u64>().min_value(2).max_value(20)) {
                let prior = state.current_epoch();
                state = Machine::transition(&state, E::Spawn { now_ms }).unwrap().0;
                let epoch = state.current_epoch();
                assert_eq!(epoch.value(), generation);
                assert_eq!(state, S::Starting { epoch });
                assert!(!state.is_epoch_alive(epoch));
                reach.mark("starting");
                assert!(matches!(
                    Machine::transition(&state, E::Spawn { now_ms }),
                    Err(TransitionError::NotAllowed { .. })
                ));
                reach.mark("busy");
                state = Machine::transition(&state, E::Started { epoch }).unwrap().0;
                assert_eq!(state, S::Ready { epoch });
                assert!(state.is_epoch_alive(epoch));
                assert!(!state.is_epoch_alive(prior));
                reach.mark("ready");
                if let Some(was_crash) = crashed {
                    reach.mark(if was_crash {
                        "crash_restart"
                    } else {
                        "clean_restart"
                    });
                }
                for stale in [
                    E::Started { epoch: prior },
                    E::Crash {
                        epoch: prior,
                        backoff_until_ms: now_ms,
                    },
                    E::Stop { epoch: prior },
                    E::Stopped { epoch: prior },
                ] {
                    assert_eq!(
                        Machine::transition(&state, stale),
                        Err(TransitionError::Stale)
                    );
                    reach.mark("stale");
                }
                now_ms += case.draw(gs::integers::<i64>().min_value(1).max_value(1000));
                if case.draw(gs::booleans()) {
                    state = Machine::transition(
                        &state,
                        E::Crash {
                            epoch,
                            backoff_until_ms: now_ms,
                        },
                    )
                    .unwrap()
                    .0;
                    assert_eq!(
                        state,
                        S::Unhealthy {
                            last_epoch: epoch,
                            backoff_until_ms: now_ms
                        }
                    );
                    reach.mark("unhealthy");
                    assert_eq!(
                        Machine::transition(&state, E::Spawn { now_ms: now_ms - 1 }),
                        Err(TransitionError::Domain(AccountRefusal::RestartBackoff))
                    );
                    reach.mark("backoff");
                    crashed = Some(true);
                } else {
                    state = Machine::transition(&state, E::Stop { epoch }).unwrap().0;
                    assert_eq!(state, S::Stopping { epoch });
                    assert!(!state.is_epoch_alive(epoch));
                    reach.mark("stopping");
                    state = Machine::transition(&state, E::Stopped { epoch }).unwrap().0;
                    assert_eq!(state, S::Stopped { last_epoch: epoch });
                    reach.mark("stopped");
                    crashed = Some(false);
                }
                assert!(!state.is_epoch_alive(epoch));
            }
            assert_eq!(
                Machine::transition(
                    &S::Stopped {
                        last_epoch: DoorEpoch::MAX
                    },
                    E::Spawn { now_ms }
                ),
                Err(TransitionError::Domain(AccountRefusal::EpochExhausted))
            );
            reach.mark("exhausted");
        },
    );
}

/// Selection may place a session on a door exactly when the machine would let it
/// start one now, or when one is already starting or ready; a cooldown is reported
/// only while a crash backoff is still in the future.
#[test]
fn new_session_availability_follows_the_spawn_rule() {
    campaign(
        &[
            "stopped",
            "starting",
            "ready",
            "stopping",
            "unhealthy_cooling",
            "unhealthy_exact_boundary",
            "unhealthy_ready",
        ],
        |case, reach| {
            let epoch = DoorEpoch::initial().next().unwrap();
            let backoff_until_ms = case.draw(gs::integers::<i64>().min_value(1).max_value(10_000));
            let now_ms = match case.draw(gs::integers::<u8>().max_value(3)) {
                0 => backoff_until_ms - 1,
                1 => backoff_until_ms,
                2 => backoff_until_ms + 1,
                _ => case.draw(gs::integers::<i64>().min_value(0).max_value(10_001)),
            };
            let state = match case.draw(gs::integers::<u8>().max_value(4)) {
                0 => S::initial(),
                1 => S::Starting { epoch },
                2 => S::Ready { epoch },
                3 => S::Stopping { epoch },
                _ => S::Unhealthy {
                    last_epoch: epoch,
                    backoff_until_ms,
                },
            };
            let availability = state.new_session_availability(now_ms);
            let expected = match state {
                S::Stopped { .. } | S::Unhealthy { .. } => {
                    Machine::transition(&state, E::Spawn { now_ms }).is_ok()
                }
                S::Starting { .. } | S::Ready { .. } => true,
                S::Stopping { .. } => false,
            };
            assert_eq!(availability.serves_new_sessions, expected);
            let cooling = matches!(state, S::Unhealthy { .. }) && backoff_until_ms > now_ms;
            assert_eq!(
                availability.cooldown_until_ms,
                cooling.then_some(backoff_until_ms)
            );
            reach.mark(match state {
                S::Stopped { .. } => "stopped",
                S::Starting { .. } => "starting",
                S::Ready { .. } => "ready",
                S::Stopping { .. } => "stopping",
                S::Unhealthy { .. } if now_ms < backoff_until_ms => {
                    assert!(!availability.serves_new_sessions);
                    "unhealthy_cooling"
                }
                S::Unhealthy { .. } if now_ms == backoff_until_ms => {
                    assert!(availability.serves_new_sessions);
                    assert_eq!(availability.cooldown_until_ms, None);
                    "unhealthy_exact_boundary"
                }
                S::Unhealthy { .. } => "unhealthy_ready",
            });
        },
    );
}
