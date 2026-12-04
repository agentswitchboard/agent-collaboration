//! Pure independent-oracle property checks for `notice_due_with_cadence` (notices/DEL-01, R1/V1).
//! The oracle derives epoch-grid alignment from raw seconds without importing any production
//! grid helper (`central_engine_model::aligned_strictly_after` or `NoticeCadence::seconds`).
use super::notice_due_with_cadence;
use workspace_model::{NoticeCadence, Timestamp};

/// Independent pure spec oracle: the smallest whole-second epoch multiple of `step_seconds`
/// strictly after `(secs, nanos)`.
fn oracle_due_epoch_seconds(secs: i64, nanos: u32, cadence: NoticeCadence) -> i64 {
    let step = match cadence {
        NoticeCadence::M15 => 15 * 60_i64,
        NoticeCadence::M25 => 25 * 60_i64,
        NoticeCadence::M55 => 55 * 60_i64,
    };
    let _ = nanos; // Whole-second floor `secs` is always <= `(secs, nanos) < secs + 1`.
    // For any instant `t = secs + nanos/1e9` with `0 <= nanos < 1e9`, the largest multiple of
    // `step` that is `<= t` is `secs.div_euclid(step) * step`, so the first multiple strictly
    // greater than `t` is always `(secs.div_euclid(step) + 1) * step`.
    (secs.div_euclid(step) + 1) * step
}

#[test]
fn notice_due_matches_independent_epoch_grid_oracle_across_boundaries_and_cadence_switches() {
    let cadences = [NoticeCadence::M15, NoticeCadence::M25, NoticeCadence::M55];
    let samples: &[(i64, u32)] = &[
        (-3_600, 0),
        (-1, 999_999_999),
        (0, 0),
        (0, 1),
        (899, 999_999_999),
        (900, 0),
        (900, 1),
        (1_500, 0),
        (1_500, 500_000_000),
        (3_299, 999_999_999),
        (3_300, 0),
        (1_764_000_000, 0),
        (1_764_000_000, 123_456_789),
        (1_893_456_000, 0),
        (1_893_456_060, 999_000_000),
        (2_500_000_000, 42),
    ];

    for &(secs, nanos) in samples {
        let now = Timestamp::from_timestamp(secs, nanos).expect("sample timestamp");
        for cadence in cadences {
            let actual = notice_due_with_cadence(now, cadence).expect("due timestamp");
            let expected_secs = oracle_due_epoch_seconds(secs, nanos, cadence);
            let expected = Timestamp::from_timestamp(expected_secs, 0).expect("expected due");
            assert_eq!(
                actual, expected,
                "cadence {cadence:?} at ({secs}, {nanos}) diverged from independent oracle"
            );
            assert!(actual > now, "due time must be strictly after decision_at");
            let step = i64::from(cadence.seconds());
            assert_eq!(actual.timestamp().rem_euclid(step), 0);
            assert_eq!(actual.timestamp_subsec_nanos(), 0);
            assert!(
                actual.timestamp() - secs <= step,
                "due time must lie within one cadence period"
            );
        }
    }

    // Verify all 9 pairwise cadence transitions recompute cleanly from `now` onto the new grid.
    let anchor = Timestamp::from_timestamp(1_893_456_060, 250_000_000).expect("anchor");
    for first in cadences {
        let first_due = notice_due_with_cadence(anchor, first).expect("first due");
        for second in cadences {
            let switched_due = notice_due_with_cadence(anchor, second).expect("switched due");
            assert_eq!(
                switched_due.timestamp(),
                oracle_due_epoch_seconds(
                    anchor.timestamp(),
                    anchor.timestamp_subsec_nanos(),
                    second
                ),
                "switching {first:?} -> {second:?} must align strictly to new cadence grid"
            );
            if first == second {
                assert_eq!(first_due, switched_due);
            }
        }
    }
}
