use super::*;
use crate::test_support::campaign;
use hegel::generators as gs;

#[test]
fn slope_uses_one_duration_reset_and_clock_segment() {
    campaign(
        &[
            "unknown",
            "insufficient",
            "low",
            "normal",
            "stale",
            "reset",
            "projection",
        ],
        |case, reach| {
            let estimator = QuotaRunRateEstimator::new(60_000);
            let burned = case.draw(gs::integers::<u32>().min_value(1).max_value(4999));
            let reset = 8_000_000;
            let obs = |at, remaining| QuotaRunRateObservation {
                window_minutes: 300,
                observed_at_ms: at,
                remaining_bps: remaining,
                reset_at_ms: reset,
            };
            let start = obs(100, 5000);
            let last = obs(900_100, 5000 - burned);
            let mut samples = vec![
                QuotaRunRateObservation {
                    reset_at_ms: reset - 1,
                    ..obs(0, 9000)
                },
                QuotaRunRateObservation {
                    window_minutes: 200,
                    ..obs(0, 10_000)
                },
                obs(900_101, 0),
            ];
            let estimate = |entries: &[_]| estimator.estimate(900_100, 300, reset, entries);
            assert_eq!(estimate(&samples).freshness, QuotaFreshness::Unknown);
            reach.mark("unknown");
            samples.push(last);
            assert_eq!(estimate(&samples).confidence, Confidence::Insufficient);
            reach.mark("insufficient");
            samples.push(start);
            assert_eq!(estimate(&samples).confidence, Confidence::Low);
            reach.mark("low");
            samples.push(obs(500_000, 5000 - burned / 2));
            let result = estimate(&samples);
            assert_eq!(
                (result.freshness, result.confidence),
                (QuotaFreshness::Fresh, Confidence::Normal)
            );
            reach.mark("normal");
            assert_eq!(result.bps_per_hour, Some(burned * 4));
            reach.mark("reset");
            assert_eq!(
                result.projected_exhaustion_ms,
                Some(900_100 + i64::from(5000 - burned) * 3_600_000 / i64::from(burned * 4))
            );
            reach.mark("projection");
            let stale = estimator.estimate(960_102, 300, reset, &samples);
            assert_eq!(
                (stale.freshness, stale.confidence, stale.bps_per_hour),
                (QuotaFreshness::Stale, Confidence::Stale, None)
            );
            reach.mark("stale");
        },
    );
}
