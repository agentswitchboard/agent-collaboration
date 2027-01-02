//! Independent-oracle property checks for `notice_due_with_cadence` and retry-mark alignment
//! (`notices/DEL-01`, R1/V1). Strictly in-memory (zero SQLite, zero Tokio, zero network).
use central_engine_model::next_five_minute_mark;
use workspace_model::{NoticeCadence, Timestamp};

use super::notice_due_with_cadence;

/// Independent pure spec oracle: strictly next multiple of `cadence` seconds after `(secs, nanos)`
/// using Euclidean integer division without importing production grid helpers.
fn oracle_due_epoch_seconds(secs: i64, _nanos: u32, cadence: NoticeCadence) -> i64 {
    let step: i64 = match cadence {
        NoticeCadence::M10 => 10 * 60,
        NoticeCadence::M25 => 25 * 60,
        NoticeCadence::M55 => 55 * 60,
    };
    (secs.div_euclid(step) + 1) * step
}

/// Independent pure spec oracle for the 5-minute Engine retry grid (`next_five_minute_mark`).
fn oracle_five_minute_mark_seconds(secs: i64) -> i64 {
    (secs.div_euclid(300) + 1) * 300
}

#[test]
fn notice_due_matches_independent_epoch_grid_oracle_across_boundaries_and_cadence_switches() {
    let cadences = [NoticeCadence::M10, NoticeCadence::M25, NoticeCadence::M55];
    let sample_instants: &[(i64, u32)] = &[
        (0, 0),
        (0, 1),
        (0, 999_999_999),
        (599, 999_999_999),
        (600, 0),
        (600, 1),
        (-600, 0),
        (899, 999_999_999),
        (900, 0),
        (900, 1),
        (1_499, 500_000_000),
        (1_500, 0),
        (1_500, 1),
        (3_299, 999_999_999),
        (3_300, 0),
        (3_300, 1),
        (1_763_380_800, 0),
        (1_763_380_800, 123_000_000),
        (1_763_380_799, 999_000_000),
        (-1, 500_000_000),
        (-900, 0),
        (-901, 0),
    ];

    for &(secs, nanos) in sample_instants {
        let now = Timestamp::from_timestamp(secs, nanos).expect("valid sample timestamp");
        for cadence in cadences {
            let actual = notice_due_with_cadence(now, cadence).expect("due timestamp");
            let expected_secs = oracle_due_epoch_seconds(secs, nanos, cadence);
            let expected = Timestamp::from_timestamp(expected_secs, 0).expect("expected timestamp");
            assert_eq!(
                actual, expected,
                "cadence {cadence:?} at ({secs}, {nanos}) diverged from independent oracle"
            );
            assert!(actual > now, "due time must be strictly after decision_at");
            let step = i64::from(cadence.seconds());
            assert_eq!(actual.timestamp().rem_euclid(step), 0);
            assert_eq!(actual.timestamp_subsec_nanos(), 0);
            assert!(
                actual.timestamp() - now.timestamp() <= step,
                "due time must lie within one cadence period"
            );
        }
    }

    // Verify all 9 pairwise cadence transitions recompute cleanly from `now` onto the new grid.
    let anchor = Timestamp::from_timestamp(1_763_381_234, 456_000_000).expect("anchor");
    for first in cadences {
        let first_due = notice_due_with_cadence(anchor, first).expect("first due");
        for second in cadences {
            let switched_due = notice_due_with_cadence(anchor, second).expect("switched due");
            let expected_secs = oracle_due_epoch_seconds(
                anchor.timestamp(),
                anchor.timestamp_subsec_nanos(),
                second,
            );
            assert_eq!(
                switched_due,
                Timestamp::from_timestamp(expected_secs, 0).expect("expected"),
                "switching {first:?} -> {second:?} must align strictly to new cadence grid"
            );
            assert!(switched_due > anchor);
            if first == second {
                assert_eq!(switched_due, first_due);
            }
        }
    }
}

#[test]
fn randomized_cadence_and_retry_grid_sweep_matches_independent_oracle() {
    let cadences = [NoticeCadence::M10, NoticeCadence::M25, NoticeCadence::M55];
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next_u64 = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        state
    };
    let mut exact_grid_hits = 0usize;
    let mut subsecond_hits = 0usize;
    let mut negative_epoch_hits = 0usize;

    for i in 0..1_000usize {
        let raw_secs = match i % 10 {
            0 => i64::try_from(next_u64() % 100_000).expect("bounded") * 300, // exact 5-min grid boundary
            1 => -i64::try_from(next_u64() % 1_000_000).expect("bounded") - 1, // negative epoch
            _ => i64::try_from(next_u64() % 4_102_444_800).expect("bounded"), // 1970..2100
        };
        let nanos = if i % 3 == 0 {
            0
        } else {
            u32::try_from(next_u64() % 999_999_999).expect("bounded") + 1
        };
        if raw_secs.rem_euclid(300) == 0 && nanos == 0 {
            exact_grid_hits += 1;
        }
        if nanos > 0 {
            subsecond_hits += 1;
        }
        if raw_secs < 0 {
            negative_epoch_hits += 1;
        }

        let now = Timestamp::from_timestamp(raw_secs, nanos).expect("valid generated timestamp");
        for cadence in cadences {
            let actual = notice_due_with_cadence(now, cadence).expect("cadence due");
            let expected =
                Timestamp::from_timestamp(oracle_due_epoch_seconds(raw_secs, nanos, cadence), 0)
                    .expect("oracle due");
            assert_eq!(actual, expected);
            assert!(actual > now);
        }

        // Verify 5-minute retry mark oracle matches `next_five_minute_mark`.
        let retry_actual = next_five_minute_mark(now).expect("retry mark");
        let retry_expected =
            Timestamp::from_timestamp(oracle_five_minute_mark_seconds(raw_secs), 0)
                .expect("oracle retry");
        assert_eq!(retry_actual, retry_expected);
        assert!(retry_actual > now);
    }

    assert!(exact_grid_hits > 0 && subsecond_hits > 0 && negative_epoch_hits > 0);
}
