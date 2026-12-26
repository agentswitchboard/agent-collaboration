use super::*;
use crate::test_support::campaign;
use hegel::generators as gs;
use switchboard_account_contracts::QuotaRunRateObservation;

impl QuotaRunRateEstimator {
    fn reference(
        self,
        now_ms: i64,
        window_minutes: u32,
        reset_at_ms: i64,
        observations: &[QuotaRunRateObservation],
    ) -> QuotaRunRateEstimate {
        let segment = observations.iter().filter(|o| {
            o.window_minutes == window_minutes
                && o.reset_at_ms == reset_at_ms
                && o.observed_at_ms <= now_ms
        });
        let Some(last) = segment.clone().max_by_key(|o| o.observed_at_ms) else {
            return QuotaRunRateEstimate::default();
        };
        if now_ms >= reset_at_ms
            || now_ms.saturating_sub(last.observed_at_ms) > self.freshness_window_ms
        {
            return QuotaRunRateEstimate {
                freshness: QuotaFreshness::Stale,
                confidence: Confidence::Stale,
                ..Default::default()
            };
        }
        let first = segment
            .clone()
            .min_by_key(|o| o.observed_at_ms)
            .unwrap_or(last);
        let span = last.observed_at_ms.abs_diff(first.observed_at_ms);
        if span == 0 {
            return QuotaRunRateEstimate {
                freshness: QuotaFreshness::Fresh,
                confidence: Confidence::Insufficient,
                ..Default::default()
            };
        }
        let burned = first.remaining_bps.saturating_sub(last.remaining_bps);
        let rate = u32::try_from(u64::from(burned) * HOUR_MS / span).unwrap_or(u32::MAX);
        let runway = (u64::from(last.remaining_bps) * HOUR_MS).checked_div(u64::from(rate));
        let normal = last.observed_at_ms.saturating_sub(first.observed_at_ms)
            >= NORMAL_CONFIDENCE_MIN_SPAN_MS
            && segment.into_iter().any(|o| {
                o.observed_at_ms > first.observed_at_ms && o.observed_at_ms < last.observed_at_ms
            });
        QuotaRunRateEstimate {
            freshness: QuotaFreshness::Fresh,
            confidence: if normal {
                Confidence::Normal
            } else {
                Confidence::Low
            },
            bps_per_hour: Some(rate),
            projected_exhaustion_ms: runway
                .map(|ms| last.observed_at_ms.saturating_add_unsigned(ms)),
        }
    }
}

fn estimate_and_compare(
    now: i64,
    reset: i64,
    entries: &[QuotaRunRateObservation],
) -> QuotaRunRateEstimate {
    let estimator = QuotaRunRateEstimator::new(60_000);
    let mut period: Vec<_> = entries
        .iter()
        .copied()
        .filter(|o| o.window_minutes == 300 && o.reset_at_ms == reset && o.observed_at_ms <= now)
        .collect();
    // Input order breaks ties like ascending IDs in the old store.
    period.sort_by_key(|o| o.observed_at_ms);
    let span = period
        .first()
        .zip(period.last())
        .map(|(&first, &last)| RunRateSpan {
            first,
            last,
            has_middle: period.iter().any(|o| {
                first.observed_at_ms < o.observed_at_ms && o.observed_at_ms < last.observed_at_ms
            }),
        });
    let result = estimator.estimate(now, span);
    assert_eq!(result, estimator.reference(now, 300, reset, entries));
    result
}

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
            let estimate = |entries: &[_]| estimate_and_compare(900_100, reset, entries);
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
            let stale = estimate_and_compare(960_102, reset, &samples);
            assert_eq!(
                (stale.freshness, stale.confidence, stale.bps_per_hour),
                (QuotaFreshness::Stale, Confidence::Stale, None)
            );
            reach.mark("stale");
        },
    );
}

#[test]
fn span_matches_the_history_estimator_including_time_ties_and_moved_resets() {
    campaign(&["ties", "mixed"], |case, reach| {
        let reset = 2_000_000;
        let now = 1_500_000;
        let mut samples = Vec::new();
        for _ in 0..2 {
            samples.push(QuotaRunRateObservation {
                observed_at_ms: now,
                remaining_bps: case.draw(gs::integers::<u32>().max_value(10_000)),
                window_minutes: 300,
                reset_at_ms: reset,
            });
        }
        assert_eq!(
            estimate_and_compare(now, reset, &samples).confidence,
            Confidence::Insufficient
        );
        reach.mark("ties");
        let count = case.draw(gs::integers::<u8>().min_value(1).max_value(20));
        for _ in 0..count {
            let at = case.draw(gs::integers::<i64>().min_value(0).max_value(16)) * 100_000;
            samples.push(QuotaRunRateObservation {
                observed_at_ms: at,
                remaining_bps: case.draw(gs::integers::<u32>().max_value(10_000)),
                window_minutes: 300,
                reset_at_ms: reset - case.draw(gs::integers::<i64>().min_value(0).max_value(1)),
            });
        }
        estimate_and_compare(now, reset, &samples);
        estimate_and_compare(reset, reset, &samples);
        reach.mark("mixed");
    });
}
