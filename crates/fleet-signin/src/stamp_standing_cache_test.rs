use super::{StampHealth, StampStanding, StandingCache, StandingEvent, StandingMachine};
use crate::organization_authority::StoredStampRead;
use fleet_identity_protocol::UnixSeconds;
use fleet_runtime_ports::SyncTime;
use hegel::{TestCase, generators as gs};
use state_machine_core::check_state_machine_transitions;

const INSIDE_VERIFIED_WINDOW: SyncTime = SyncTime::from_unix_millis(15_000);

fn standing_observation_cases() -> [StampHealth; 4] {
    [
        StampHealth::Unchecked,
        StampHealth::Unprovisioned,
        StampHealth::Verified {
            issued_at: UnixSeconds(10),
            expires_at: UnixSeconds(20),
        },
        StampHealth::Refused,
    ]
}

fn current_generation(cache: &StandingCache) -> super::StandingGeneration {
    cache.state.lock().unwrap().generation
}

#[test]
fn the_standing_table_covers_every_state_and_event() {
    let states = standing_observation_cases();
    let events = states.map(StandingEvent::Observed);
    let pairs = states.into_iter().flat_map(|state| {
        events
            .iter()
            .cloned()
            .chain([StandingEvent::Invalidate])
            .map(move |event| (state, event))
    });
    check_state_machine_transitions::<StandingMachine>(pairs).unwrap();
}

#[hegel::test(test_cases = 256)]
fn standing_uses_the_first_definitive_observation_after_each_invalidation(case: TestCase) {
    const SAMPLES: [i64; 5] = [9_999, 10_000, 19_999, 20_000, 20_001];
    let cache = StandingCache::default();
    let mut first_definitive = None;
    for _ in 0..case.draw(gs::integers::<usize>().min_value(1).max_value(32)) {
        let action = case.draw(gs::integers::<usize>().max_value(4));
        if let Some(observed) = standing_observation_cases().get(action) {
            cache.observe_health(current_generation(&cache), *observed);
            if action != 0 && first_definitive.is_none() {
                first_definitive = Some(action);
            }
        } else {
            cache.invalidate_cached_standing();
            first_definitive = None;
        }

        assert_eq!(cache.needs_check().is_some(), first_definitive.is_none());
        for now in SAMPLES {
            let expected = match first_definitive {
                Some(1) => StampStanding::Unprovisioned,
                Some(2) if (10_000..20_000).contains(&now) => StampStanding::Valid,
                _ => StampStanding::Refused,
            };
            assert_eq!(
                cache.cached_standing_at(SyncTime::from_unix_millis(now)),
                expected
            );
        }
    }
}

/// An unlocked reader samples the stamp, a provisioning write commits and
/// invalidates, then the reader records what it saw before the write.
#[test]
fn an_observation_sampled_before_an_invalidation_never_settles_the_standing() {
    let cache = StandingCache::default();
    let observed_under = cache.needs_check().expect("a fresh cache needs a check");

    cache.invalidate_cached_standing();
    cache.record_stamp_observation(observed_under, &StoredStampRead::Unprovisioned, None);

    let fresh = cache
        .needs_check()
        .expect("the stale observation leaves the standing unchecked");
    assert_ne!(fresh, observed_under);
    assert_eq!(
        cache.cached_standing_at(INSIDE_VERIFIED_WINDOW),
        StampStanding::Refused
    );

    cache.record_stamp_observation(fresh, &StoredStampRead::Unprovisioned, None);
    assert_eq!(cache.needs_check(), None);
    assert_eq!(
        cache.cached_standing_at(INSIDE_VERIFIED_WINDOW),
        StampStanding::Unprovisioned
    );
}

#[test]
fn a_stale_verified_observation_cannot_make_a_replaced_stamp_valid() {
    let cache = StandingCache::default();
    let observed_under = cache.needs_check().expect("a fresh cache needs a check");

    cache.invalidate_cached_standing();
    cache.observe_health(
        observed_under,
        StampHealth::Verified {
            issued_at: UnixSeconds(10),
            expires_at: UnixSeconds(20),
        },
    );

    assert!(cache.needs_check().is_some());
    assert_eq!(
        cache.cached_standing_at(INSIDE_VERIFIED_WINDOW),
        StampStanding::Refused
    );
}

#[hegel::test(test_cases = 256)]
fn only_observations_sampled_after_the_latest_invalidation_settle(case: TestCase) {
    let cache = StandingCache::default();
    let mut samples = Vec::new();
    let mut invalidations = 0_usize;
    for _ in 0..case.draw(gs::integers::<usize>().min_value(1).max_value(16)) {
        if case.draw(gs::booleans()) {
            if let Some(generation) = cache.needs_check() {
                samples.push((generation, invalidations));
            }
        } else {
            cache.invalidate_cached_standing();
            invalidations += 1;
        }
    }
    let Some((generation, sampled_after)) = samples
        .get(case.draw(gs::integers::<usize>().max_value(16)))
        .copied()
    else {
        return;
    };

    cache.record_stamp_observation(generation, &StoredStampRead::Unprovisioned, None);

    let settled = cache.needs_check().is_none();
    assert_eq!(settled, sampled_after == invalidations);
}
