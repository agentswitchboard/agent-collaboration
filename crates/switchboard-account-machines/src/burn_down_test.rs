use super::*;
use crate::test_support::campaign;
use hegel::generators as gs;

fn rate_only_capacity(quota: &ProfileQuotaHealth, now_ms: i64) -> Result<BurnDown, Reason> {
    assess_burn_down(
        Some(quota),
        None,
        ProfileLoadSnapshot::default(),
        &BTreeMap::new(),
        None,
        now_ms,
    )
}

#[test]
fn only_a_timed_windowless_rejection_can_expire() {
    let mut quota = ProfileQuotaHealth {
        ordinary_usage_allowed: Some(false),
        ..Default::default()
    };
    assert_eq!(
        rate_only_capacity(&quota, i64::MAX),
        Err(Reason::OrdinaryUsageDisallowed)
    );
    quota.ordinary_usage_allowed = None;
    quota.spend_control_reached = Some(true);
    assert_eq!(
        rate_only_capacity(&quota, i64::MAX),
        Err(Reason::SpendControlReached)
    );
    quota.reset_at_ms = Some(61_100);
    assert_eq!(
        rate_only_capacity(&quota, 61_099),
        Err(Reason::SpendControlReached)
    );
    assert_eq!(
        rate_only_capacity(&quota, 61_100),
        Ok(BurnDown {
            tier: CapacityTier::Normal,
            weight: 1
        })
    );
    quota.windows.push(window(300, 0, 120_000));
    assert_eq!(
        rate_only_capacity(&quota, 61_101),
        Err(Reason::SpendControlReached)
    );
}

#[test]
fn mixed_refusals_preserve_the_untimed_block() {
    use switchboard_account_contracts::QuotaUpdateKind;
    let timed = ProfileQuotaHealth {
        rate_limit_reached_type: Some(RateLimitReachedType::AccountQuota),
        ordinary_usage_allowed: Some(false),
        reset_at_ms: Some(20),
        ..Default::default()
    };
    for untimed in [
        ProfileQuotaHealth {
            ordinary_usage_allowed: Some(false),
            ..Default::default()
        },
        ProfileQuotaHealth {
            spend_control_reached: Some(true),
            ..Default::default()
        },
    ] {
        for (first, second) in [(&untimed, &timed), (&timed, &untimed)] {
            let (merged, _) =
                crate::merge_quota_health(Some(first), second, QuotaUpdateKind::SparseIncremental);
            assert_eq!(merged.reset_at_ms, None);
            assert!(rate_only_capacity(&merged, 20).is_err());
        }
    }
}

#[test]
fn rate_only_deadlines_release_at_the_exact_injected_millisecond() {
    campaign(
        &[
            "rate", "spend", "before", "equal", "after", "untimed", "windowed",
        ],
        |case, reach| {
            let reset = case.draw(gs::integers::<i64>().min_value(1).max_value(i64::MAX - 1));
            let spend = case.draw(gs::booleans());
            let mut quota = ProfileQuotaHealth {
                ordinary_usage_allowed: Some(false),
                spend_control_reached: Some(spend),
                rate_limit_reached_type: Some(if spend {
                    RateLimitReachedType::SpendLimit
                } else {
                    RateLimitReachedType::AccountQuota
                }),
                reset_at_ms: Some(reset),
                ..Default::default()
            };
            let blocked = Err(Reason::OrdinaryUsageDisallowed);
            let released = Ok(BurnDown {
                tier: CapacityTier::Normal,
                weight: 1,
            });
            assert_eq!(rate_only_capacity(&quota, reset - 1), blocked);
            reach.mark("before");
            assert_eq!(rate_only_capacity(&quota, reset), released);
            reach.mark("equal");
            assert_eq!(rate_only_capacity(&quota, reset + 1), released);
            reach.mark("after");
            reach.mark(if spend { "spend" } else { "rate" });
            quota.windows.push(window(300, 0, reset));
            assert_eq!(rate_only_capacity(&quota, reset + 1), blocked);
            reach.mark("windowed");
            quota.windows.clear();
            quota.reset_at_ms = None;
            assert_eq!(rate_only_capacity(&quota, i64::MAX), blocked);
            reach.mark("untimed");
        },
    );
}

fn capacity(windows: Vec<QuotaWindow>, floor: Option<u16>, burn: u32) -> Result<BurnDown, Reason> {
    let rates = windows
        .iter()
        .map(|w| {
            (
                w.window_minutes,
                QuotaRunRateEstimate {
                    freshness: QuotaFreshness::Fresh,
                    bps_per_hour: Some(burn),
                    ..Default::default()
                },
            )
        })
        .collect();
    let quota = ProfileQuotaHealth {
        windows,
        ..Default::default()
    };
    assess_burn_down(
        Some(&quota),
        floor.map(|v| WeeklyQuotaFloorBps::try_from(v).unwrap()),
        ProfileLoadSnapshot::default(),
        &rates,
        None,
        0,
    )
}
fn window(minutes: u32, bps: u32, reset: i64) -> QuotaWindow {
    let used = u8::try_from((10_000 - bps) / 100).unwrap();
    QuotaWindow::new(
        minutes,
        QuotaWindowKind::from_minutes(minutes),
        used,
        bps,
        Some(reset),
    )
    .unwrap()
}

#[test]
fn drain_requires_runway_in_each_present_window() {
    campaign(
        &[
            "weekly",
            "dual",
            "rolling",
            "short_100",
            "weekly_200",
            "horizon",
            "dual_normal_horizon",
            "floor",
            "cushion",
            "refused",
            "no_windows",
            "runway",
        ],
        |case, reach| {
            let rate = case.draw(gs::integers::<u32>().min_value(1).max_value(4000));
            let weekly = window(10080, rate + 200, 3_600_000);
            let short = window(300, rate + 100, 3_600_000);
            let single = capacity(vec![weekly], None, rate).unwrap();
            assert_eq!(single.tier, CapacityTier::Drain);
            reach.mark("weekly");
            assert_eq!(
                single,
                capacity(vec![weekly, window(300, 10_000, 3_600_000)], None, rate).unwrap()
            );
            reach.mark("dual");
            assert_eq!(
                capacity(vec![weekly, short], None, rate).unwrap().tier,
                CapacityTier::Drain
            );
            assert_eq!(
                capacity(vec![weekly, window(300, rate + 99, 3_600_000)], None, rate)
                    .unwrap()
                    .tier,
                CapacityTier::Conserve
            );
            reach.mark("short_100");
            assert_eq!(
                capacity(vec![window(10080, rate + 199, 3_600_000)], None, rate)
                    .unwrap()
                    .tier,
                CapacityTier::Conserve
            );
            reach.mark("weekly_200");
            let short_reset = case.draw(gs::integers::<i64>().min_value(1).max_value(18_000_000));
            for (reset, tier) in [
                (172_800_000, CapacityTier::Drain),
                (172_800_001, CapacityTier::Normal),
            ] {
                assert_eq!(
                    capacity(vec![window(10080, 9000, reset)], None, 0)
                        .unwrap()
                        .tier,
                    tier
                );
                let dual = vec![window(300, 9000, short_reset), window(10080, 9000, reset)];
                assert_eq!(
                    capacity(dual, None, 0).unwrap().tier,
                    tier,
                    "weekly reset {reset}"
                );
            }
            reach.mark("horizon");
            reach.mark("dual_normal_horizon");
            for (buffer, tier) in [(100, CapacityTier::Normal), (99, CapacityTier::Conserve)] {
                assert_eq!(
                    capacity(vec![window(2880, rate + buffer, 3_600_000)], None, rate)
                        .unwrap()
                        .tier,
                    tier
                );
            }
            reach.mark("rolling");
            let floor = case.draw(gs::integers::<u16>().max_value(1500));
            let min = u32::from(floor);
            if min > 0 {
                assert_eq!(
                    capacity(vec![window(10080, min, 3_600_000)], Some(floor), 0),
                    Err(Reason::BelowWeeklyQuotaFloor)
                );
                reach.mark("floor");
            }
            assert_eq!(
                capacity(vec![window(10080, min + 300, 3_600_000)], Some(floor), 0)
                    .unwrap()
                    .tier,
                CapacityTier::Conserve
            );
            assert_eq!(
                capacity(vec![window(10080, min + 301, 3_600_000)], Some(floor), 0)
                    .unwrap()
                    .tier,
                CapacityTier::Drain
            );
            reach.mark("cushion");
            assert!(
                WeeklyQuotaFloorBps::try_from(case.draw(gs::integers::<u16>().min_value(1501)))
                    .is_err()
            );
            reach.mark("refused");
            assert_eq!(
                capacity(Vec::new(), None, rate).unwrap().tier,
                CapacityTier::Normal
            );
            let blocked = ProfileQuotaHealth {
                rate_limit_reached_type: Some(RateLimitReachedType::AccountQuota),
                ..Default::default()
            };
            assert_eq!(
                crate::selection::summary_block(&blocked),
                Some(Reason::RateLimitReached)
            );
            reach.mark("no_windows");
            for (tested_window, runout, tier) in [
                (weekly, 899_999, CapacityTier::Conserve),
                (weekly, 900_000, CapacityTier::Drain),
                (
                    window(2880, 9000, 3_600_000),
                    899_999,
                    CapacityTier::Conserve,
                ),
                (window(2880, 9000, 3_600_000), 900_000, CapacityTier::Normal),
            ] {
                let quota = ProfileQuotaHealth {
                    windows: vec![tested_window],
                    ..Default::default()
                };
                let rates = BTreeMap::from([(
                    tested_window.window_minutes,
                    QuotaRunRateEstimate {
                        projected_exhaustion_ms: Some(runout),
                        ..Default::default()
                    },
                )]);
                assert_eq!(
                    assess_burn_down(
                        Some(&quota),
                        None,
                        ProfileLoadSnapshot::default(),
                        &rates,
                        None,
                        0
                    )
                    .unwrap()
                    .tier,
                    tier
                );
            }
            reach.mark("runway");
        },
    );
}

#[test]
fn unlimited_credits_only_back_overflow_and_never_bypass_refusals() {
    use RateLimitReachedType as Limit;
    use switchboard_account_contracts::BucketQuotaHealth;

    campaign(
        &[
            "included",
            "exhausted",
            "absent",
            "floor",
            "ordinary",
            "spend",
            "limit",
            "bucket",
        ],
        |case, reach| {
            let remaining = case.draw(gs::integers::<u32>().min_value(201).max_value(10_000));
            let assess = |quota: &ProfileQuotaHealth, floor| {
                assess_burn_down(
                    Some(quota),
                    floor,
                    ProfileLoadSnapshot::default(),
                    &BTreeMap::new(),
                    Some("requested"),
                    0,
                )
            };
            let mut quota = ProfileQuotaHealth {
                credits_unlimited: Some(true),
                ..Default::default()
            };
            assert_eq!(
                assess(&quota, None).unwrap().tier,
                CapacityTier::CreditReserve
            );
            reach.mark("absent");
            for (bps, reset, tier) in [
                (remaining, 3_600_000, CapacityTier::Drain),
                (remaining, 172_800_001, CapacityTier::Normal),
                (199, 3_600_000, CapacityTier::Conserve),
            ] {
                quota.windows = vec![window(10080, bps, reset)];
                let included = assess(&quota, None).unwrap();
                assert_eq!(included.tier, tier);
                assert_eq!(included, capacity(quota.windows.clone(), None, 0).unwrap());
            }
            reach.mark("included");
            quota.windows = vec![window(10080, remaining, 3_600_000), window(300, 0, 900_000)];
            for limit in [
                None,
                Some(Limit::ShortWindow),
                Some(Limit::WeeklyWindow),
                Some(Limit::RollingWindow),
            ] {
                quota.rate_limit_reached_type = limit;
                assert_eq!(
                    assess(&quota, None).unwrap().tier,
                    CapacityTier::CreditReserve
                );
                assert_eq!(crate::selection::summary_block(&quota), None);
            }
            reach.mark("exhausted");
            quota.rate_limit_reached_type = None;
            let floor =
                WeeklyQuotaFloorBps::try_from(case.draw(gs::integers::<u16>().max_value(1500)))
                    .unwrap();
            assert_eq!(assess(&quota, Some(floor)), Err(Reason::RateLimitReached));
            reach.mark("floor");
            quota.ordinary_usage_allowed = Some(false);
            assert_eq!(assess(&quota, None), Err(Reason::OrdinaryUsageDisallowed));
            reach.mark("ordinary");
            quota.ordinary_usage_allowed = Some(true);
            quota.spend_control_reached = Some(true);
            assert_eq!(assess(&quota, None), Err(Reason::SpendControlReached));
            reach.mark("spend");
            quota.spend_control_reached = Some(false);
            for limit in [Limit::SpendLimit, Limit::ModelBucket, Limit::AccountQuota] {
                quota.rate_limit_reached_type = Some(limit);
                assert_eq!(assess(&quota, None), Err(Reason::RateLimitReached));
            }
            reach.mark("limit");
            quota.rate_limit_reached_type = None;
            for name in ["other", "requested"] {
                quota.buckets.insert(
                    name.into(),
                    BucketQuotaHealth::new(name.into(), None, Some(0), None).unwrap(),
                );
                if name == "other" {
                    assert_eq!(
                        assess(&quota, None).unwrap().tier,
                        CapacityTier::CreditReserve
                    );
                }
            }
            assert_eq!(assess(&quota, None), Err(Reason::BucketExhausted));
            reach.mark("bucket");
        },
    );
}
