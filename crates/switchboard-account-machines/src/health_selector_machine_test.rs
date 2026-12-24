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
fn table_includes_every_health_reclassification() {
    let states = [S::Unknown, S::Healthy, S::Degraded, S::Blocked]
        .map(|state| AccountHealth { state, quota: None });
    check_table::<Machine>(
        &states,
        &[
            observe(None, 1, Kind::AuthoritativeFull),
            observe(Some(true), 1, Kind::AuthoritativeFull),
            observe(Some(false), 1, Kind::AuthoritativeFull),
        ],
    );
}

fn observe_history(
    case: &hegel::TestCase,
    reach: &mut ReachTracker,
    state: &mut AccountHealth,
    start: i64,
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
            reach.mark("stale");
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
        let status = match expected {
            None => S::Degraded,
            Some(false) => S::Blocked,
            Some(true) => S::Healthy,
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
            reach.mark("refresh");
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
        if state.state == S::Degraded && next.state == S::Healthy && kind == Kind::AuthoritativeFull
        {
            reach.mark("degraded_recovery");
        }
        reach.mark(next.state_tag());
        *state = next;
    }
}

#[test]
fn health_updates_require_authoritative_recovery() {
    campaign(
        &[
            "unknown",
            "degraded",
            "healthy",
            "blocked",
            "full",
            "sparse",
            "refresh",
            "recovered",
            "stale",
            "degraded_recovery",
        ],
        |case, reach| {
            let mut state = AccountHealth::default();
            let at = case.draw(gs::integers::<i64>().min_value(0).max_value(1_000_000));
            reach.mark(state.state_tag());
            observe_history(case, reach, &mut state, at);
        },
    );
}
