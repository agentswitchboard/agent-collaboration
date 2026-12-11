use super::{StampHealth, StampStanding, StandingCache, StandingEvent, StandingMachine};
use crate::organization_authority::StoredStampRead;
use fleet_identity_protocol::UnixSeconds;
use fleet_runtime_ports::SyncTime;
use hegel::generators as gs;
use state_machine_core::check_state_machine_transitions;
use std::collections::BTreeMap;

const INSIDE_VERIFIED_WINDOW: SyncTime = SyncTime::from_unix_millis(15_000);
const CAMPAIGN_CASES: u64 = 256;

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

/// Prints the campaign's reach and fails when any bin was never reached.
fn require_reached(campaign: &str, reached: &BTreeMap<&'static str, u64>) {
    eprintln!("{campaign} Hegel reachability (test_cases={CAMPAIGN_CASES}): {reached:?}");
    for (bin, count) in reached {
        assert!(
            *count > 0,
            "{campaign} never reached `{bin}` after its assertions (reached={reached:?})"
        );
    }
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

#[test]
fn standing_uses_the_first_definitive_observation_after_each_invalidation() {
    const SAMPLES: [i64; 5] = [9_999, 10_000, 19_999, 20_000, 20_001];
    let mut reached = BTreeMap::from([
        ("first_unprovisioned_settled", 0_u64),
        ("first_verified_settled", 0),
        ("first_refused_settled", 0),
        ("unchecked_observation_left_unchecked", 0),
        ("later_observation_ignored", 0),
        ("invalidation_reset_a_settled_standing", 0),
    ]);
    hegel::Hegel::new(|case| {
        let cache = StandingCache::default();
        let mut first_definitive = None;
        for _ in 0..case.draw(gs::integers::<usize>().min_value(1).max_value(32)) {
            let action = case.draw(gs::integers::<usize>().max_value(4));
            let settled_before = first_definitive;
            let bin = if let Some(observed) = standing_observation_cases().get(action) {
                cache.observe_health(current_generation(&cache), *observed);
                match (settled_before, action) {
                    (Some(_), _) => "later_observation_ignored",
                    (None, 0) => "unchecked_observation_left_unchecked",
                    (None, 1) => "first_unprovisioned_settled",
                    (None, 2) => "first_verified_settled",
                    (None, _) => "first_refused_settled",
                }
            } else {
                cache.invalidate_cached_standing();
                match settled_before {
                    Some(_) => "invalidation_reset_a_settled_standing",
                    None => "",
                }
            };
            if action != 4 && action != 0 && first_definitive.is_none() {
                first_definitive = Some(action);
            }
            if action == 4 {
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
            if let Some(count) = reached.get_mut(bin) {
                *count += 1;
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(CAMPAIGN_CASES))
    .run();
    require_reached("first-definitive standing", &reached);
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

/// Every generated history ends with at least one sampled generation, so each
/// case records one observation and checks it; none returns unchecked.
#[test]
fn only_observations_sampled_after_the_latest_invalidation_settle() {
    let mut reached = BTreeMap::from([
        ("stale_rejected", 0_u64),
        ("current_settled", 0),
        ("multi_invalidation_stale_rejected", 0),
    ]);
    hegel::Hegel::new(|case| {
        let cache = StandingCache::default();
        let mut samples = Vec::new();
        let mut invalidations = 0_usize;
        for _ in 0..case.draw(gs::integers::<usize>().max_value(16)) {
            if case.draw(gs::booleans()) {
                samples.push((
                    cache
                        .needs_check()
                        .expect("an unrecorded cache stays unchecked"),
                    invalidations,
                ));
            } else {
                cache.invalidate_cached_standing();
                invalidations += 1;
            }
        }
        if samples.is_empty() {
            samples.push((
                cache
                    .needs_check()
                    .expect("an unrecorded cache stays unchecked"),
                invalidations,
            ));
        }
        let chosen = case.draw(gs::integers::<usize>().max_value(samples.len() - 1));
        let (generation, sampled_after) = samples[chosen];

        cache.record_stamp_observation(generation, &StoredStampRead::Unprovisioned, None);

        let settled = cache.needs_check().is_none();
        assert_eq!(settled, sampled_after == invalidations);
        assert_eq!(
            cache.cached_standing_at(INSIDE_VERIFIED_WINDOW),
            if settled {
                StampStanding::Unprovisioned
            } else {
                StampStanding::Refused
            }
        );
        let missed = invalidations - sampled_after;
        let bin = match missed {
            0 => "current_settled",
            1 => "stale_rejected",
            _ => "multi_invalidation_stale_rejected",
        };
        if let Some(count) = reached.get_mut(bin) {
            *count += 1;
        }
    })
    .settings(hegel::Settings::new().test_cases(CAMPAIGN_CASES))
    .run();
    require_reached("latest-invalidation generation", &reached);
}
