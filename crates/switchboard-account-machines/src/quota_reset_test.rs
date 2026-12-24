use super::*;

/// What a generated quota history should do once its windows' resets arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResetOracle {
    /// Blocked strictly before the last reset, usable from the reset instant on.
    ReleasedAtLastReset,
    /// Blocked whatever the time.
    AlwaysBlocked,
}

fn reset_case(
    case: &hegel::TestCase,
    short_reset: i64,
    weekly_reset: i64,
) -> (
    ProfileQuotaHealth,
    Option<WeeklyQuotaFloorBps>,
    ResetOracle,
    &'static str,
) {
    let dated =
        |minutes, used, reset| QuotaWindow::from_minutes(minutes, used, Some(reset)).unwrap();
    let exhausted = vec![
        dated(300, 100, short_reset),
        dated(10_080, 100, weekly_reset),
    ];
    let base = ProfileQuotaHealth {
        observed_at_ms: 0,
        ordinary_usage_allowed: Some(false),
        spend_control_reached: Some(false),
        windows: exhausted.clone(),
        ..Default::default()
    };
    let timed = match case.draw(gs::integers::<u8>().max_value(2)) {
        0 => RateLimitReachedType::ShortWindow,
        1 => RateLimitReachedType::WeeklyWindow,
        _ => RateLimitReachedType::RollingWindow,
    };
    match case.draw(gs::integers::<u8>().max_value(7)) {
        0 => (
            ProfileQuotaHealth {
                rate_limit_reached_type: Some(timed),
                ..base
            },
            None,
            ResetOracle::ReleasedAtLastReset,
            "timed limit",
        ),
        1 => {
            let windows_exhausted = case.draw(gs::booleans());
            let windows = if windows_exhausted {
                exhausted
            } else {
                vec![dated(300, 10, short_reset), dated(10_080, 10, weekly_reset)]
            };
            (
                ProfileQuotaHealth { windows, ..base },
                None,
                ResetOracle::AlwaysBlocked,
                "independent refusal",
            )
        }
        2 => (
            ProfileQuotaHealth {
                ordinary_usage_allowed: if case.draw(gs::booleans()) {
                    Some(true)
                } else {
                    None
                },
                ..base
            },
            None,
            ResetOracle::ReleasedAtLastReset,
            "pure exhaustion",
        ),
        3 => (
            ProfileQuotaHealth {
                rate_limit_reached_type: Some(match case.draw(gs::integers::<u8>().max_value(2)) {
                    0 => RateLimitReachedType::SpendLimit,
                    1 => RateLimitReachedType::ModelBucket,
                    _ => RateLimitReachedType::AccountQuota,
                }),
                ..base
            },
            None,
            ResetOracle::AlwaysBlocked,
            "account-wide limit",
        ),
        4 => (
            ProfileQuotaHealth {
                rate_limit_reached_type: Some(timed),
                spend_control_reached: Some(true),
                ..base
            },
            None,
            ResetOracle::AlwaysBlocked,
            "spend control",
        ),
        5 => (
            ProfileQuotaHealth {
                rate_limit_reached_type: Some(timed),
                windows: vec![
                    dated(300, 100, short_reset),
                    QuotaWindow::from_minutes(10_080, 100, None).unwrap(),
                ],
                ..base
            },
            None,
            ResetOracle::AlwaysBlocked,
            "undated window",
        ),
        _ => (
            // An open weekly window below a configured floor until it resets.
            ProfileQuotaHealth {
                ordinary_usage_allowed: Some(true),
                windows: vec![dated(10_080, 99, weekly_reset)],
                ..base
            },
            Some(WeeklyQuotaFloorBps::try_from(500).unwrap()),
            ResetOracle::ReleasedAtLastReset,
            "weekly floor",
        ),
    }
}

/// A block that came only from timed windows ends exactly at the last window's
/// reset, and so does a weekly floor measured against a window that has reset.
/// Independent ordinary-usage refusals, account-wide limits, spend control and an
/// undated window stay blocked however much time passes.
#[test]
fn a_timed_window_block_ends_at_its_last_reset_and_no_other_block_does() {
    campaign(
        &[
            "timed limit before reset",
            "timed limit at reset",
            "pure exhaustion before reset",
            "pure exhaustion at reset",
            "weekly floor before reset",
            "weekly floor at reset",
            "independent refusal over exhausted windows",
            "independent refusal over open windows",
            "independent refusal after reset",
            "account-wide limit after reset",
            "spend control after reset",
            "undated window after reset",
        ],
        |case, reach| {
            let short_reset = case.draw(gs::integers::<i64>().min_value(1).max_value(1_000_000));
            let weekly_reset = case.draw(gs::integers::<i64>().min_value(1).max_value(1_000_000));
            let (quota, floor, oracle, label) = reset_case(case, short_reset, weekly_reset);
            let last = quota
                .windows
                .iter()
                .filter_map(|window| window.resets_at_ms)
                .max()
                .unwrap();
            // Every history meets both sides of its reset, and one instant anywhere.
            let anywhere = case.draw(gs::integers::<i64>().min_value(0).max_value(1_100_000));
            for now in [last - 1, last, last + 1, anywhere] {
                let outcome = assess_burn_down(
                    Some(&quota),
                    floor,
                    CreditUsagePolicy::Allow,
                    ProfileLoadSnapshot::default(),
                    &BTreeMap::new(),
                    None,
                    now,
                );
                match oracle {
                    ResetOracle::ReleasedAtLastReset => {
                        assert_eq!(
                            outcome.is_ok(),
                            now >= last,
                            "{label} now {now} last {last}"
                        );
                        if let Ok(burn) = outcome {
                            assert_eq!(burn.tier, CapacityTier::Conserve, "{label}");
                        }
                        if now == last {
                            reach.mark(match label {
                                "timed limit" => "timed limit at reset",
                                "pure exhaustion" => "pure exhaustion at reset",
                                _ => "weekly floor at reset",
                            });
                        } else if now == last - 1 {
                            if label == "weekly floor" {
                                assert_eq!(outcome, Err(Reason::BelowWeeklyQuotaFloor));
                            }
                            reach.mark(match label {
                                "timed limit" => "timed limit before reset",
                                "pure exhaustion" => "pure exhaustion before reset",
                                _ => "weekly floor before reset",
                            });
                        }
                    }
                    ResetOracle::AlwaysBlocked => {
                        assert!(outcome.is_err(), "{label} now {now} last {last}");
                        if label == "independent refusal" {
                            assert_eq!(outcome, Err(Reason::OrdinaryUsageDisallowed));
                            reach.mark(if quota.windows.iter().all(QuotaWindow::exhausted) {
                                "independent refusal over exhausted windows"
                            } else {
                                "independent refusal over open windows"
                            });
                        }
                        if now > last {
                            reach.mark(match label {
                                "independent refusal" => "independent refusal after reset",
                                "account-wide limit" => "account-wide limit after reset",
                                "spend control" => "spend control after reset",
                                _ => "undated window after reset",
                            });
                        }
                    }
                }
            }
        },
    );
}
