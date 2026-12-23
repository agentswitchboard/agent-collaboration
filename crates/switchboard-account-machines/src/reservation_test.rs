use super::*;
use crate::{WeightedDeficitSelector, test_support::campaign};
use hegel::generators as gs;

#[test]
fn reservations_are_visible_until_release_and_rollups_age_out() {
    campaign(
        &[
            "neutral",
            "in_flight",
            "active",
            "release",
            "rollup",
            "expired",
            "deficit",
        ],
        |case, reach| {
            let seed = case.draw(gs::integers::<u8>());
            let start = case.draw(gs::integers::<i64>().min_value(0).max_value(1_000_000));
            let profile = AccountProfileId::new_v7(1, [seed; 10]);
            let other = AccountProfileId::new_v7(2, [seed; 10]);
            let id = ReservationId::new_v7(3, [seed; 10]);
            let mut book = ReservationBook::default();
            assert!(book.reserve(id, profile, false));
            book.activate(id, start);
            assert_eq!(
                book.snapshot(profile, start),
                ProfileLoadSnapshot::default()
            );
            reach.mark("neutral");
            assert!(book.reserve(id, profile, true));
            assert!(!book.reserve(id, other, true));
            assert_eq!(book.snapshot(profile, start).in_flight_reservations, 1);
            reach.mark("in_flight");
            book.activate(id, start);
            book.activate(id, start);
            let active = book.snapshot(profile, start);
            assert_eq!(
                (
                    active.active_sessions,
                    active.in_flight_reservations,
                    active.five_min_load_units
                ),
                (1, 0, 1)
            );
            reach.mark("active");
            book.release(id);
            assert_eq!(book.snapshot(profile, start).active_sessions, 0);
            reach.mark("release");
            assert_eq!(
                book.snapshot(profile, start + 299_999).five_min_load_units,
                1
            );
            reach.mark("rollup");
            assert_eq!(
                book.snapshot(profile, start + 300_000),
                ProfileLoadSnapshot::default()
            );
            reach.mark("expired");
            let weight = case.draw(gs::integers::<u32>().min_value(1).max_value(25));
            let mut selector = WeightedDeficitSelector::default();
            let weights = BTreeMap::from([(other, 1), (profile, weight)]);
            let wins = (0..=weight)
                .filter(|_| selector.select(&weights) == Some(profile))
                .count();
            assert_eq!(u32::try_from(wins).unwrap(), weight);
            reach.mark("deficit");
        },
    );
}
