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
