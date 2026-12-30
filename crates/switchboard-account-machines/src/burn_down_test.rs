use super::*;
use crate::test_support::campaign;
use hegel::generators as gs;
use switchboard_account_contracts::QuotaWindow;

fn rate_only_capacity(quota: &ProfileQuotaHealth, now_ms: i64) -> Result<BurnDown, Reason> {
    assess_burn_down(
        Some(quota),
        None,
        CreditUsagePolicy::Allow,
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
            tier: CapacityTier::Unknown,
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
fn an_exhausted_model_bucket_refuses_its_model_until_its_exact_reset() {
    let quota = ProfileQuotaHealth {
        buckets: BTreeMap::from([(
            "model".to_owned(),
            switchboard_account_contracts::BucketQuotaHealth::new(
                "model".into(),
                Some(100),
                Some(0),
                Some(60_000),
            )
            .unwrap(),
        )]),
        ..ProfileQuotaHealth::default()
    };
    let capacity = |limit_id, now_ms| {
        assess_burn_down(
            Some(&quota),
            None,
            CreditUsagePolicy::Allow,
            ProfileLoadSnapshot::default(),
            &BTreeMap::new(),
            limit_id,
            now_ms,
        )
    };
    assert_eq!(
        capacity(Some("model"), 59_999),
        Err(Reason::BucketExhausted)
    );
    assert!(capacity(Some("other"), 59_999).is_ok());
    assert!(capacity(None, 59_999).is_ok());
    for now_ms in [60_000, 60_001] {
        assert!(capacity(Some("model"), now_ms).is_ok(), "at {now_ms}");
    }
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

/// The same window reported used up twice, once without its reset: whichever comes
/// first, the block has no end. Reported with its reset both times, it has one.
#[test]
fn a_dated_report_never_dates_an_undated_block_of_the_same_window() {
    use switchboard_account_contracts::QuotaUpdateKind;
    let refusal = Some(RateLimitReachedType::ShortWindow);
    for limit in [refusal, None] {
        let report = |resets_at_ms| ProfileQuotaHealth {
            ordinary_usage_allowed: limit.map(|_| false),
            rate_limit_reached_type: limit,
            windows: vec![QuotaWindow::from_minutes(300, 100, resets_at_ms).unwrap()],
            ..Default::default()
        };
        let merged = |first, second| {
            crate::merge_quota_health(
                Some(&report(first)),
                &report(second),
                QuotaUpdateKind::SparseIncremental,
            )
            .0
        };
        for (first, second) in [(None, Some(20)), (Some(20), None)] {
            let quota = merged(first, second);
            for now_ms in [19, 20, 21, i64::MAX] {
                assert!(rate_only_capacity(&quota, now_ms).is_err(), "{quota:?}");
            }
        }
        let dated = merged(Some(10), Some(20));
        assert!(rate_only_capacity(&dated, 19).is_err());
        assert!(rate_only_capacity(&dated, 20).is_ok());
    }
}

/// The same rule for a model's own bucket, which never touches another model's.
#[test]
fn a_dated_report_never_dates_an_undated_block_of_the_same_model() {
    use switchboard_account_contracts::{BucketQuotaHealth, QuotaUpdateKind};
    for (model, other) in [("opus", "sonnet"), ("sonnet", "opus")] {
        let report = |resets_at_ms| {
            let bucket =
                BucketQuotaHealth::new(model.into(), Some(100), Some(0), resets_at_ms).unwrap();
            ProfileQuotaHealth {
                buckets: BTreeMap::from([(model.to_owned(), bucket)]),
                ..Default::default()
            }
        };
        let admits = |first, second, limit_id, now_ms| {
            let (merged, _) = crate::merge_quota_health(
                Some(&report(first)),
                &report(second),
                QuotaUpdateKind::SparseIncremental,
            );
            assess_burn_down(
                Some(&merged),
                None,
                CreditUsagePolicy::Allow,
                ProfileLoadSnapshot::default(),
                &BTreeMap::new(),
                Some(limit_id),
                now_ms,
            )
            .is_ok()
        };
        for (first, second) in [(None, Some(20)), (Some(20), None)] {
            for now_ms in [19, 20, 21, i64::MAX] {
                assert!(!admits(first, second, model, now_ms), "{model} at {now_ms}");
                assert!(admits(first, second, other, now_ms), "{other} at {now_ms}");
            }
        }
        assert!(!admits(Some(10), Some(20), model, 19));
        assert!(admits(Some(10), Some(20), model, 20));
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
            let blocked = Err(if spend {
                Reason::SpendControlReached
            } else {
                Reason::RateLimitReached
            });
            let released = Ok(BurnDown {
                tier: CapacityTier::Unknown,
                weight: 1,
            });
            assert_eq!(rate_only_capacity(&quota, reset - 1), blocked);
            reach.mark("before");
            assert_eq!(rate_only_capacity(&quota, reset), released);
            reach.mark("equal");
            assert_eq!(rate_only_capacity(&quota, reset + 1), released);
            reach.mark("after");
            reach.mark(if spend { "spend" } else { "rate" });
            // A used-up window blocks beside the deadline until its own, later reset.
            quota.windows.push(window(300, 0, reset.saturating_add(1)));
            assert_eq!(rate_only_capacity(&quota, reset), blocked);
            assert!(rate_only_capacity(&quota, reset.saturating_add(1)).is_ok());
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
        CreditUsagePolicy::Allow,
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
            // Leave room for the 301 bps witness. Full-range boundaries run in selection_test.
            let floor = case.draw(gs::integers::<u16>().max_value(10_000 - 301));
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
                if floor == 0 {
                    CapacityTier::Drain
                } else {
                    CapacityTier::Conserve
                }
            );
            assert_eq!(
                capacity(vec![window(10080, min + 301, 3_600_000)], Some(floor), 0)
                    .unwrap()
                    .tier,
                CapacityTier::Drain
            );
            reach.mark("cushion");
            assert!(
                WeeklyQuotaFloorBps::try_from(case.draw(gs::integers::<u16>().min_value(10_001)))
                    .is_err()
            );
            reach.mark("refused");
            assert_eq!(
                capacity(Vec::new(), None, rate).unwrap().tier,
                CapacityTier::Unknown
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
                        CreditUsagePolicy::Allow,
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
                    CreditUsagePolicy::Allow,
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
            assert_eq!(assess(&quota, None).unwrap().tier, CapacityTier::Unknown);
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
                WeeklyQuotaFloorBps::try_from(case.draw(gs::integers::<u16>().max_value(10_000)))
                    .unwrap();
            if remaining <= u32::from(floor.as_bps()) {
                assert_eq!(
                    assess(&quota, Some(floor)),
                    Err(Reason::BelowWeeklyQuotaFloor)
                );
            } else {
                assert_eq!(
                    assess(&quota, Some(floor)).unwrap().tier,
                    CapacityTier::CreditReserve
                );
            }
            reach.mark("floor");
            quota.ordinary_usage_allowed = Some(false);
            assert_eq!(
                assess(&quota, None).unwrap().tier,
                CapacityTier::CreditReserve
            );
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

#[path = "quota_reset_test.rs"]
mod quota_reset_tests;

#[test]
fn credit_reserve_follows_only_active_limits_after_floor_and_account_checks() {
    use CreditUsagePolicy::{Allow, Disallow};
    use RateLimitReachedType as Limit;
    use switchboard_account_contracts::{CreditBalance, CreditsSummary as Credits};
    campaign(
        &[
            "floor and policy",
            "short only",
            "weekly reset",
            "short reset",
            "named reset",
            "untimed ordinary",
            "untimed with floor",
            "undated",
            "empty paid",
            "empty free",
            "before",
            "at",
            "after",
            "floor-1",
            "floor",
            "floor+1",
            "full with headroom",
            "hard",
            "reserve",
            "policy",
        ],
        |case, reach| {
            let reset = case.draw(gs::integers::<i64>().min_value(2).max_value(i64::MAX - 2));
            // One basis point of room is required by the floor+1 witness.
            let bps = case.draw(gs::integers::<u16>().min_value(1).max_value(9_999));
            let min = u32::from(bps);
            let short = window(300, 0, reset);
            let weekly = window(10080, 0, reset);
            let limit = case.draw(gs::sampled_from(vec![
                Some(Limit::SpendLimit),
                Some(Limit::ModelBucket),
                Some(Limit::AccountQuota),
                Some(Limit::ShortWindow),
                Some(Limit::WeeklyWindow),
                Some(Limit::RollingWindow),
                Some(Limit::OrdinaryQuotaReached),
                Some(Limit::UntimedOrdinaryQuota),
                None,
            ]));
            let spend = case.draw(gs::booleans());
            let refused = case.draw(gs::booleans());
            for (label, windows, signal, control, ordinary) in [
                ("empty", vec![], None, false, false),
                ("short only", vec![short], None, false, false),
                (
                    "weekly reset",
                    vec![window(300, 0, reset + 2), weekly],
                    None,
                    false,
                    false,
                ),
                (
                    "short reset",
                    vec![short, window(10080, 0, reset + 2)],
                    None,
                    false,
                    false,
                ),
                (
                    "named reset",
                    vec![window(300, 9000, reset)],
                    Some(Limit::ShortWindow),
                    false,
                    false,
                ),
                (
                    "undated",
                    vec![QuotaWindow::from_minutes(300, 100, None).unwrap()],
                    None,
                    false,
                    false,
                ),
                (
                    "floor-1",
                    vec![short, window(10080, min - 1, reset)],
                    None,
                    false,
                    false,
                ),
                (
                    "floor",
                    vec![short, window(10080, min, reset)],
                    None,
                    false,
                    false,
                ),
                (
                    "floor+1",
                    vec![short, window(10080, min + 1, reset)],
                    None,
                    false,
                    false,
                ),
                (
                    "full with headroom",
                    vec![
                        QuotaWindow::new(10080, QuotaWindowKind::Weekly, 100, min + 1, Some(reset))
                            .unwrap(),
                    ],
                    None,
                    false,
                    false,
                ),
                ("signals", vec![short, weekly], limit, spend, refused),
                ("no windows", vec![], limit, spend, refused),
                (
                    "untimed with floor",
                    vec![short, window(10080, min + 1, reset + 2)],
                    Some(Limit::UntimedOrdinaryQuota),
                    false,
                    refused,
                ),
            ] {
                let mut q = ProfileQuotaHealth {
                    windows,
                    rate_limit_reached_type: signal,
                    // Even an explicit account deadline cannot release an untimed refusal.
                    reset_at_ms: (label == "untimed with floor").then_some(reset),
                    spend_control_reached: Some(control),
                    ordinary_usage_allowed: Some(!ordinary),
                    ..Default::default()
                };
                for (now, edge) in [(reset - 1, "before"), (reset, "at"), (reset + 1, "after")] {
                    // Only the generated two-window or named-short cases can date a signal.
                    let hard = matches!(
                        signal,
                        Some(Limit::SpendLimit | Limit::ModelBucket | Limit::AccountQuota)
                    );
                    let timed = matches!(
                        signal,
                        Some(
                            Limit::ShortWindow
                                | Limit::WeeklyWindow
                                | Limit::RollingWindow
                                | Limit::OrdinaryQuotaReached
                        )
                    ) && !q.windows.is_empty();
                    let exhausted = q.windows.iter().any(|w| {
                        w.resets_at_ms.is_none_or(|t| t > now)
                            && (w.used_percent() == 100 || w.remaining_basis_points() == 0)
                    });
                    let limited =
                        exhausted || ((ordinary || signal.is_some()) && !(timed && now >= reset));
                    let weekly = q.windows.iter().find(|w| {
                        w.kind == QuotaWindowKind::Weekly
                            && w.resets_at_ms.is_none_or(|at| at > now)
                    });
                    for floor in [None, Some(0), Some(bps)] {
                        let threshold = u32::from(floor.unwrap_or(0));
                        let protected = threshold > 0
                            && weekly.is_some_and(|w| w.remaining_basis_points() <= threshold);
                        for policy in [Disallow, Allow] {
                            let mut free_usable = false;
                            for (credits, paid) in [
                                (Credits::None, false),
                                (
                                    Credits::Limited {
                                        balance: CreditBalance::new("0").unwrap(),
                                    },
                                    false,
                                ),
                                (
                                    Credits::Limited {
                                        balance: CreditBalance::new("0.25").unwrap(),
                                    },
                                    true,
                                ),
                                (Credits::Unlimited, true),
                                (Credits::AvailableUnknownBalance, true),
                            ] {
                                q.credits_availability = Some(credits);
                                let expected = if control {
                                    Err(Reason::SpendControlReached)
                                } else if hard {
                                    Err(Reason::RateLimitReached)
                                } else if protected {
                                    Err(Reason::BelowWeeklyQuotaFloor)
                                } else if !limited {
                                    Ok(false)
                                } else if !paid {
                                    Err(if ordinary {
                                        Reason::OrdinaryUsageDisallowed
                                    } else {
                                        Reason::RateLimitReached
                                    })
                                } else if threshold > 0 && weekly.is_none() {
                                    Err(Reason::BelowWeeklyQuotaFloor)
                                } else if policy == Disallow {
                                    Err(Reason::CreditsBlockedByPolicy)
                                } else {
                                    Ok(true)
                                };
                                let result = assess_burn_down(
                                    Some(&q),
                                    floor.map(|v| WeeklyQuotaFloorBps::try_from(v).unwrap()),
                                    policy,
                                    Default::default(),
                                    &BTreeMap::new(),
                                    None,
                                    now,
                                )
                                .map(|b| b.tier == CapacityTier::CreditReserve);
                                assert_eq!(
                                    result, expected,
                                    "{label} {edge} {q:?} {policy:?} {floor:?}"
                                );
                                if !paid {
                                    free_usable = result.is_ok();
                                } else if free_usable {
                                    assert_eq!(result, Ok(false));
                                }
                                if policy == Disallow {
                                    assert_ne!(result, Ok(true));
                                }
                                if result == Ok(true) {
                                    reach.mark("reserve");
                                }
                                if result == Err(Reason::CreditsBlockedByPolicy) {
                                    reach.mark("policy");
                                }
                                if hard && !control {
                                    reach.mark("hard");
                                }
                                if protected
                                    && limited
                                    && paid
                                    && policy == Disallow
                                    && !control
                                    && !hard
                                {
                                    reach.mark("floor and policy");
                                }
                                if label == "empty" {
                                    reach.mark(if paid { "empty paid" } else { "empty free" });
                                }
                            }
                        }
                    }
                    reach.mark(edge);
                    if label == "signals" && signal == Some(Limit::UntimedOrdinaryQuota) && !control
                    {
                        reach.mark("untimed ordinary");
                    }
                    if !matches!(label, "empty" | "signals" | "no windows") {
                        reach.mark(label);
                    }
                }
            }
        },
    );
}
