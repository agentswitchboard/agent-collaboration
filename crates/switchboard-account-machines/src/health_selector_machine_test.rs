use super::*;
use crate::test_support::{campaign, check_table};
use AccountHealthAndSelectionMachine as Machine;
use HealthEvent as E;
use HealthState as S;
use QuotaUpdateKind as Kind;
use hegel::generators as gs;
use reach_test_support::ReachTracker;

fn observe(allowed: Option<bool>, observed_at_ms: i64, kind: Kind) -> E {
    E::Observe {
        quota: ProfileQuotaHealth {
            ordinary_usage_allowed: allowed,
            spend_control_reached: Some(false),
            observed_at_ms,
            ..Default::default()
        },
        kind,
    }
}

#[test]
fn table_includes_reclassification_and_both_drain_counts() {
    let states = [
        S::Unknown,
        S::Healthy,
        S::Degraded,
        S::Blocked,
        S::Draining { active_sessions: 1 },
        S::Draining { active_sessions: 0 },
        S::Retired,
    ]
    .map(|state| AccountHealth { state, quota: None });
    check_table::<Machine>(
        &states,
        &[
            observe(None, 1, Kind::AuthoritativeFull),
            observe(Some(true), 1, Kind::AuthoritativeFull),
            observe(Some(false), 1, Kind::AuthoritativeFull),
            E::Drain { active_sessions: 1 },
            E::SessionEnded,
            E::RetireComplete,
        ],
    );
}

fn observe_history(
    case: &hegel::TestCase,
    reach: &mut ReachTracker,
    state: &mut AccountHealth,
    start: i64,
    draining: Option<u32>,
) {
    let steps = case.draw(gs::integers::<u8>().min_value(3).max_value(20));
    for _ in 0..steps {
        let kind = if case.draw(gs::booleans()) {
            Kind::AuthoritativeFull
        } else {
            Kind::SparseIncremental
        };
        let allowed = match case.draw(gs::integers::<u8>().max_value(2)) {
            0 => None,
            1 => Some(false),
            _ => Some(true),
        };
        let delta = case.draw(gs::integers::<i64>().min_value(-1).max_value(3));
        let at = state
            .quota
            .as_ref()
            .map_or(start, |q| q.observed_at_ms + delta);
        let result = Machine::transition(state, observe(allowed, at, kind));
        if state.quota.is_some() && delta < 0 {
            assert_eq!(result, Err(TransitionError::Stale));
            reach.mark(if draining.is_some() {
                "stale_draining"
            } else {
                "stale"
            });
            continue;
        }

        // This generator keeps spend clear and varies only ordinary usage.
        // Only a full read explicitly allowing ordinary usage can lift a block.
        let prior = state.quota.as_ref().and_then(|q| q.ordinary_usage_allowed);
        let blocked = prior == Some(false);
        let expected = match kind {
            Kind::SparseIncremental if blocked => Some(false),
            Kind::SparseIncremental => allowed.or(prior),
            Kind::AuthoritativeFull if blocked && allowed.is_none() => Some(false),
            Kind::AuthoritativeFull => allowed,
        };
        let status = match (draining, expected) {
            (Some(active_sessions), _) => S::Draining { active_sessions },
            (None, None) => S::Degraded,
            (None, Some(false)) => S::Blocked,
            (None, Some(true)) => S::Healthy,
        };
        let (next, effects) = result.unwrap();
        assert_eq!(next.state, status);
        assert_eq!(
            next.quota,
            Some(ProfileQuotaHealth {
                ordinary_usage_allowed: expected,
                spend_control_reached: Some(false),
                observed_at_ms: at,
                ..Default::default()
            })
        );
        if blocked && kind == Kind::SparseIncremental && allowed == Some(true) {
            assert_eq!(effects, [AccountHealthEffect::RefreshRateLimits]);
            reach.mark(if draining.is_some() {
                "refresh_draining"
            } else {
                "refresh"
            });
        } else {
            assert!(effects.is_empty());
        }
        if blocked && expected == Some(true) {
            reach.mark("recovered");
        }
        reach.mark(match kind {
            Kind::AuthoritativeFull => "full",
            Kind::SparseIncremental => "sparse",
        });
        if draining.is_some() {
            reach.mark("observe_draining");
        }
        reach.mark(next.state_tag());
        *state = next;
    }
}

#[test]
fn health_updates_cannot_bypass_drain_or_undo_retirement() {
    campaign(
        &[
            "unknown",
            "degraded",
            "blocked",
            "healthy",
            "refresh",
            "full",
            "sparse",
            "recovered",
            "observe_draining",
            "stale_draining",
            "refresh_draining",
            "stale",
            "draining",
            "busy",
            "empty",
            "retired",
            "terminal",
            "not_allowed",
        ],
        |case, reach| {
            let mut state = AccountHealth::default();
            let at = case.draw(gs::integers::<i64>().min_value(0).max_value(1_000_000));
            assert_eq!(state.state, S::Unknown);
            reach.mark("unknown");
            observe_history(case, reach, &mut state, at, None);
            let count = case.draw(gs::integers::<u32>().max_value(40));
            state = Machine::transition(
                &state,
                E::Drain {
                    active_sessions: count,
                },
            )
            .unwrap()
            .0;
            assert_eq!(
                state.state,
                S::Draining {
                    active_sessions: count
                }
            );
            reach.mark("draining");
            assert!(matches!(
                Machine::transition(&state, E::Drain { active_sessions: 0 }),
                Err(TransitionError::NotAllowed { .. })
            ));
            reach.mark("not_allowed");
            observe_history(case, reach, &mut state, at, Some(count));
            for remaining in (0..count).rev() {
                assert_eq!(
                    Machine::transition(&state, E::RetireComplete),
                    Err(TransitionError::Domain(AccountRefusal::SessionsRemain))
                );
                reach.mark("busy");
                state = Machine::transition(&state, E::SessionEnded).unwrap().0;
                assert_eq!(
                    state.state,
                    S::Draining {
                        active_sessions: remaining
                    }
                );
            }
            assert!(matches!(
                Machine::transition(&state, E::SessionEnded),
                Err(TransitionError::NotAllowed { .. })
            ));
            reach.mark("empty");
            state = Machine::transition(&state, E::RetireComplete).unwrap().0;
            assert!(state.is_terminal());
            assert_eq!(state.state, S::Retired);
            reach.mark("retired");
            assert_eq!(
                Machine::transition(
                    &state,
                    observe(Some(true), at + 200, Kind::AuthoritativeFull)
                ),
                Err(TransitionError::Stale)
            );
            reach.mark("terminal");
        },
    );
}
