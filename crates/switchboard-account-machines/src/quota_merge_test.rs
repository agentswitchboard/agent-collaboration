use super::*;
use crate::account_block::{AccountBlock, account_block};
use crate::{CapacityTier, assess_burn_down, test_support::campaign};
use CreditUsagePolicy::{Allow, Disallow};
use QuotaUpdateKind as Kind;
use RateLimitReachedType as Limit;
use hegel::generators as gs;
use switchboard_account_contracts::{
    BucketQuotaHealth, CreditBalance, CreditUsagePolicy, CreditsSummary,
    ProfileIneligibilityReason as Reason, RateLimitReachedType,
};

fn sample(used: u8, at: i64) -> ProfileQuotaHealth {
    let windows = [300, 10080]
        .map(|m| QuotaWindow::from_minutes(m, used, None).unwrap())
        .to_vec();
    let bucket =
        BucketQuotaHealth::new("model".into(), Some(used), Some(100 - used), None).unwrap();
    ProfileQuotaHealth {
        ordinary_usage_allowed: Some(true),
        spend_control_reached: Some(false),
        observed_at_ms: at,
        windows,
        buckets: [("model".into(), bucket)].into(),
        ..Default::default()
    }
}

#[test]
fn remaining_capacity_confirms_recovery_but_an_unknown_bucket_does_not() {
    campaign(
        &["unknown_bucket", "remaining_only", "zero_remaining"],
        |case, reach| {
            let remaining = case.draw(gs::integers::<u8>().min_value(1).max_value(100));
            let at = case.draw(gs::integers::<i64>().min_value(1).max_value(10_000));
            let mut blocked = sample(100, at);
            blocked.ordinary_usage_allowed = Some(false);
            let mut read = sample(case.draw(gs::integers::<u8>().max_value(99)), at + 1);
            for (amount, label) in [
                (None, "unknown_bucket"),
                (Some(0), "zero_remaining"),
                (Some(remaining), "remaining_only"),
            ] {
                read.buckets.insert(
                    "model".into(),
                    BucketQuotaHealth::new("model".into(), None, amount, None).unwrap(),
                );
                let (merged, effects) =
                    merge_quota_health(Some(&blocked), &read, Kind::AuthoritativeFull);
                assert!(effects.is_empty());
                if amount == Some(remaining) {
                    assert_eq!(merged, read);
                } else {
                    assert_eq!(merged.ordinary_usage_allowed, Some(false));
                    assert!(merged.buckets["model"].exhausted());
                }
                reach.mark(label);
            }
        },
    );
}

const ORDINARY: u8 = 1;
const SPEND: u8 = 2;
const RATE: u8 = 4;
const SHORT: u8 = 8;
const WEEKLY: u8 = 16;
const BUCKET: u8 = 32;

fn block_subset(mask: u8, at: i64, used: u8) -> ProfileQuotaHealth {
    let mut current = sample(used, at);
    let exhausted = sample(100, at);
    if mask & ORDINARY != 0 {
        current.ordinary_usage_allowed = Some(false);
    }
    if mask & SPEND != 0 {
        current.spend_control_reached = Some(true);
    }
    if mask & RATE != 0 {
        current.rate_limit_reached_type = Some(RateLimitReachedType::AccountQuota);
    }
    if mask & SHORT != 0 {
        current.windows[0] = exhausted.windows[0];
    }
    if mask & WEEKLY != 0 {
        current.windows[1] = exhausted.windows[1];
    }
    if mask & BUCKET != 0 {
        current.buckets = exhausted.buckets;
    }
    current
}

#[test]
fn sparse_and_incomplete_full_reads_never_clear_a_block() {
    campaign(
        &[
            "ordinary_only",
            "spend_only",
            "rate_only",
            "short_only",
            "weekly_only",
            "bucket_only",
            "combined",
            "sparse",
            "refresh",
            "null_full",
            "missing_bucket",
            "missing_window",
            "partial",
            "recover",
            "stale",
            "new_block",
        ],
        |case, reach| {
            let at = case.draw(gs::integers::<i64>().min_value(1).max_value(10_000));
            // Give isolated signals substantial weight while allowing every nonempty combination.
            let mask = if case.draw(gs::booleans()) {
                1u8 << case.draw(gs::integers::<u8>().max_value(5))
            } else {
                case.draw(gs::integers::<u8>().min_value(1).max_value(63))
            };
            let used = case.draw(gs::integers::<u8>().max_value(99));
            let mut blocked = block_subset(mask, at, used);
            let recovery = sample(used, at + 1);
            let (mut current, effects) =
                merge_quota_health(Some(&blocked), &recovery, Kind::SparseIncremental);
            assert_eq!(current, block_subset(mask, at + 1, used));
            assert_eq!(effects, [AccountHealthEffect::RefreshRateLimits]);
            reach.mark("sparse");
            reach.mark("refresh");

            let mut incomplete = recovery.clone();
            incomplete.ordinary_usage_allowed = None;
            incomplete.spend_control_reached = None;
            let (null_read, effects) =
                merge_quota_health(Some(&current), &incomplete, Kind::AuthoritativeFull);
            assert!(effects.is_empty());
            let mut expected = current.clone();
            if mask & ORDINARY == 0 {
                expected.ordinary_usage_allowed = None;
            }
            if mask & SPEND == 0 {
                expected.spend_control_reached = None;
            }
            assert_eq!(null_read, expected);
            reach.mark("null_full");
            for (bit, label) in [
                (SHORT, "missing_window"),
                (WEEKLY, "missing_window"),
                (BUCKET, "missing_bucket"),
            ] {
                if mask & bit == 0 {
                    continue;
                }
                let mut partial = recovery.clone();
                match bit {
                    SHORT => {
                        partial.windows.remove(0);
                    }
                    WEEKLY => {
                        partial.windows.remove(1);
                    }
                    _ => partial.buckets.clear(),
                }
                assert_eq!(
                    merge_quota_health(Some(&current), &partial, Kind::AuthoritativeFull),
                    (current.clone(), vec![])
                );
                reach.mark(label);
            }
            reach.mark(match mask {
                ORDINARY => "ordinary_only",
                SPEND => "spend_only",
                RATE => "rate_only",
                SHORT => "short_only",
                WEEKLY => "weekly_only",
                BUCKET => "bucket_only",
                _ => "combined",
            });

            let mut active = mask;
            for _ in 0..case.draw(gs::integers::<u8>().min_value(1).max_value(12)) {
                let next_block = 1u8 << case.draw(gs::integers::<u8>().max_value(5));
                let partial = block_subset(next_block, at + 1, used);
                let (merged, effects) =
                    merge_quota_health(Some(&current), &partial, Kind::AuthoritativeFull);
                active |= next_block;
                assert_eq!(merged, block_subset(active, at + 1, used));
                assert!(effects.is_empty());
                reach.mark("partial");
                current = merged;
            }
            let (clear, effects) =
                merge_quota_health(Some(&current), &recovery, Kind::AuthoritativeFull);
            assert_eq!(clear, recovery);
            assert!(effects.is_empty());
            reach.mark("recover");
            assert_eq!(
                merge_quota_health(Some(&clear), &blocked, Kind::AuthoritativeFull).0,
                clear
            );
            reach.mark("stale");
            blocked.observed_at_ms = at + 2;
            assert_eq!(
                merge_quota_health(Some(&clear), &blocked, Kind::SparseIncremental).0,
                blocked
            );
            reach.mark("new_block");
        },
    );
}

#[test]
fn each_independent_summary_signal_requires_its_own_refresh() {
    let recovery = sample(1, 2);
    for blocked in [
        ProfileQuotaHealth {
            ordinary_usage_allowed: Some(false),
            ..sample(1, 1)
        },
        ProfileQuotaHealth {
            spend_control_reached: Some(true),
            ..sample(1, 1)
        },
        ProfileQuotaHealth {
            rate_limit_reached_type: Some(RateLimitReachedType::SpendLimit),
            reset_at_ms: Some(45_000),
            ..sample(1, 1)
        },
    ] {
        let (merged, effects) =
            merge_quota_health(Some(&blocked), &recovery, Kind::SparseIncremental);
        assert_eq!(
            merged,
            ProfileQuotaHealth {
                observed_at_ms: 2,
                ..blocked
            }
        );
        assert_eq!(effects, [AccountHealthEffect::RefreshRateLimits]);
        let cleared = merge_quota_health(Some(&merged), &recovery, Kind::AuthoritativeFull).0;
        assert_eq!(cleared.reset_at_ms, None);
        let null = ProfileQuotaHealth {
            observed_at_ms: 3,
            ..Default::default()
        };
        let preserved = merge_quota_health(Some(&merged), &null, Kind::AuthoritativeFull).0;
        assert_eq!(preserved.reset_at_ms, merged.reset_at_ms);
        assert_eq!(
            preserved.ordinary_usage_allowed == Some(false),
            merged.ordinary_usage_allowed == Some(false)
        );
        assert_eq!(
            preserved.spend_control_reached == Some(true),
            merged.spend_control_reached == Some(true)
        );
        assert_eq!(
            preserved.rate_limit_reached_type,
            merged.rate_limit_reached_type
        );
    }
}

#[test]
fn sparse_refusal_keeps_one_credit_observation_until_explicit_replacement() {
    let unlimited = ProfileQuotaHealth {
        observed_at_ms: 4,
        credits_unlimited: Some(true),
        credits_availability: Some(CreditsSummary::Unlimited),
        ..Default::default()
    };
    let amount = CreditsSummary::Limited {
        balance: CreditBalance::new("0.25").unwrap(),
    };
    let patch = ProfileQuotaHealth {
        observed_at_ms: 4,
        credits_availability: Some(amount.clone()),
        ..Default::default()
    };
    let sparse = |old: &ProfileQuotaHealth, new: &ProfileQuotaHealth| {
        merge_quota_health(Some(old), new, Kind::SparseIncremental).0
    };
    let limited = sparse(&unlimited, &patch);
    assert_eq!(limited.credits_summary(), amount);
    assert_ne!(limited.credits_unlimited, Some(true));
    let refusal = ProfileQuotaHealth {
        observed_at_ms: 5,
        rate_limit_reached_type: Some(RateLimitReachedType::ShortWindow),
        ..Default::default()
    };
    assert_eq!(
        sparse(&ProfileQuotaHealth::default(), &refusal).credits_availability,
        None
    );
    let merged = sparse(&limited, &refusal);
    assert_eq!(merged.credits_summary(), amount);
    assert_eq!(
        crate::burn_down::uses_credit_reserve(&merged, None, CreditUsagePolicy::Disallow, 5),
        Err(Reason::CreditsBlockedByPolicy)
    );
    assert_eq!(sparse(&merged, &unlimited), merged);
    let depleted = ProfileQuotaHealth {
        credits_availability: Some(CreditsSummary::None),
        ..refusal.clone()
    };
    assert_eq!(
        sparse(&merged, &depleted).credits_summary(),
        CreditsSummary::None
    );
    assert_eq!(
        merge_quota_health(Some(&limited), &refusal, Kind::AuthoritativeFull)
            .0
            .credits_availability,
        None
    );
    let hard = ProfileQuotaHealth {
        rate_limit_reached_type: Some(RateLimitReachedType::SpendLimit),
        ..unlimited
    };
    assert_eq!(
        sparse(&hard, &refusal).rate_limit_reached_type,
        Some(RateLimitReachedType::SpendLimit)
    );
}

fn selected_tier(
    quota: &ProfileQuotaHealth,
    policy: CreditUsagePolicy,
    now: i64,
) -> Result<CapacityTier, Reason> {
    assess_burn_down(
        Some(quota),
        None,
        policy,
        Default::default(),
        &Default::default(),
        None,
        now,
    )
    .map(|capacity| capacity.tier)
}

fn dated_refusal(limit: Limit, reset: i64) -> ProfileQuotaHealth {
    let minutes = if limit == Limit::WeeklyWindow {
        10_080
    } else if limit == Limit::RollingWindow {
        2880
    } else {
        300
    };
    ProfileQuotaHealth {
        rate_limit_reached_type: Some(limit),
        windows: vec![QuotaWindow::from_minutes(minutes, 100, Some(reset)).unwrap()],
        ..Default::default()
    }
}

#[test]
fn standing_ordinary_refusals_never_borrow_a_later_window_reset() {
    const RESET: i64 = 1_000_000;
    let codex = ProfileQuotaHealth {
        ordinary_usage_allowed: Some(false),
        windows: vec![QuotaWindow::from_minutes(300, 10, Some(RESET)).unwrap()],
        ..Default::default()
    };
    let undated = ProfileQuotaHealth {
        rate_limit_reached_type: Some(Limit::ShortWindow),
        ..Default::default()
    };
    let untyped = ProfileQuotaHealth {
        ordinary_usage_allowed: Some(false),
        ..Default::default()
    };
    for standing in [codex, undated, untyped] {
        let no_credits = if standing.ordinary_usage_allowed == Some(false) {
            Reason::OrdinaryUsageDisallowed
        } else {
            Reason::RateLimitReached
        };
        for limit in [
            Limit::OrdinaryQuotaReached,
            Limit::ShortWindow,
            Limit::WeeklyWindow,
            Limit::RollingWindow,
        ] {
            let dated = dated_refusal(limit, RESET);
            for (first, second) in [(&standing, &dated), (&dated, &standing)] {
                for paid in [true, false] {
                    let mut old = first.clone();
                    old.credits_availability = paid.then(|| CreditsSummary::Limited {
                        balance: CreditBalance::new("58395").unwrap(),
                    });
                    let (merged, _) =
                        merge_quota_health(Some(&old), second, Kind::SparseIncremental);
                    for now in [RESET - 1, RESET, RESET + 1, i64::MAX] {
                        assert_eq!(
                            selected_tier(&merged, Disallow, now),
                            Err(if paid {
                                Reason::CreditsBlockedByPolicy
                            } else {
                                no_credits
                            }),
                            "{merged:?} at {now}"
                        );
                        assert_eq!(
                            selected_tier(&merged, Allow, now),
                            if paid {
                                Ok(CapacityTier::CreditReserve)
                            } else {
                                Err(no_credits)
                            }
                        );
                    }
                    assert!(has_unexplained_refusal(&merged));
                    assert_eq!(account_block(&merged), AccountBlock::Untimed);
                    assert_eq!(
                        merged.rate_limit_reached_type,
                        Some(Limit::UntimedOrdinaryQuota)
                    );
                    assert_sparse_recovery_needs_full_read(merged, RESET);
                }
            }
        }
    }
}

fn assert_sparse_recovery_needs_full_read(mut current: ProfileQuotaHealth, reset: i64) {
    let mut renewed = dated_refusal(Limit::ShortWindow, reset);
    renewed.reset_at_ms = Some(reset);
    renewed.ordinary_usage_allowed = Some(true);
    for patch in [renewed, ProfileQuotaHealth::default()] {
        let (next, effects) = merge_quota_health(Some(&current), &patch, Kind::SparseIncremental);
        assert_eq!(effects, [AccountHealthEffect::RefreshRateLimits]);
        assert_eq!(
            next.rate_limit_reached_type,
            Some(Limit::UntimedOrdinaryQuota)
        );
        assert_eq!(next.reset_at_ms, None);
        assert_eq!(account_block(&next), AccountBlock::Untimed);
        current = next;
    }
    let healthy = healthy_read();
    let (partial, _) = merge_quota_health(
        Some(&current),
        &ProfileQuotaHealth {
            spend_control_reached: None,
            ..healthy.clone()
        },
        Kind::AuthoritativeFull,
    );
    assert_eq!(account_block(&partial), AccountBlock::Untimed);
    let (recovered, effects) =
        merge_quota_health(Some(&partial), &healthy, Kind::AuthoritativeFull);
    assert_eq!(recovered, healthy);
    assert!(effects.is_empty());
}

fn healthy_read() -> ProfileQuotaHealth {
    ProfileQuotaHealth {
        ordinary_usage_allowed: Some(true),
        spend_control_reached: Some(false),
        windows: [300, 2880, 10_080]
            .map(|m| QuotaWindow::from_minutes(m, 0, None).unwrap())
            .into(),
        ..Default::default()
    }
}

#[test]
fn workspace_refusals_always_outrank_ordinary_credit_reserve() {
    for (limit, spend_control, reason) in [
        (Limit::AccountQuota, false, Reason::RateLimitReached),
        (Limit::SpendLimit, false, Reason::RateLimitReached),
        (Limit::ModelBucket, false, Reason::RateLimitReached),
        (Limit::SpendLimit, true, Reason::SpendControlReached),
    ] {
        let hard = ProfileQuotaHealth {
            rate_limit_reached_type: Some(limit),
            spend_control_reached: Some(spend_control),
            credits_availability: Some(CreditsSummary::Unlimited),
            ..Default::default()
        };
        for window in [Limit::OrdinaryQuotaReached, Limit::ShortWindow] {
            let dated = dated_refusal(window, 20);
            for (old, incoming) in [(&hard, &dated), (&dated, &hard)] {
                let (merged, _) = merge_quota_health(Some(old), incoming, Kind::SparseIncremental);
                assert_eq!(merged.rate_limit_reached_type, Some(limit));
                assert_eq!(selected_tier(&merged, Allow, 20), Err(reason));
            }
        }
    }
}

fn draw_reading(case: &hegel::TestCase, reset: i64) -> ProfileQuotaHealth {
    let mut windows = Vec::new();
    for minutes in [300, 2880, 10_080] {
        if case.draw(gs::booleans()) {
            let used = if case.draw(gs::booleans()) {
                100
            } else {
                case.draw(gs::integers::<u8>().max_value(99))
            };
            let deadline = case.draw(gs::sampled_from(vec![None, Some(reset), Some(reset + 1)]));
            windows.push(QuotaWindow::from_minutes(minutes, used, deadline).unwrap());
        }
    }
    ProfileQuotaHealth {
        windows,
        rate_limit_reached_type: case.draw(gs::sampled_from(vec![
            None,
            Some(Limit::ShortWindow),
            Some(Limit::WeeklyWindow),
            Some(Limit::RollingWindow),
            Some(Limit::OrdinaryQuotaReached),
            Some(Limit::UntimedOrdinaryQuota),
            Some(Limit::SpendLimit),
            Some(Limit::ModelBucket),
            Some(Limit::AccountQuota),
        ])),
        ordinary_usage_allowed: case.draw(gs::optional(gs::booleans())),
        spend_control_reached: case.draw(gs::optional(gs::booleans())),
        reset_at_ms: case.draw(gs::booleans()).then_some(reset),
        ..Default::default()
    }
}

// Guarantee the premise independently of Switchboard's classification of the pair.
fn draw_standing_refusal(case: &hegel::TestCase, reset: i64) -> ProfileQuotaHealth {
    let mut reading = draw_reading(case, reset);
    reading.reset_at_ms = None;
    if reading.rate_limit_reached_type.is_none() {
        reading.ordinary_usage_allowed = Some(false);
    } else if case.draw(gs::booleans()) {
        reading.windows.clear();
    } else {
        reading.windows.retain(|w| w.window_minutes != 300);
        reading
            .windows
            .push(QuotaWindow::from_minutes(300, 100, None).unwrap());
    }
    reading
}

#[test]
fn sparse_merges_preserve_standing_refusals_until_full_recovery() {
    campaign(
        &[
            "standing first",
            "standing second",
            "workspace",
            "spend control",
            "paid",
            "dated window",
            "account deadline",
            "full recovery",
        ],
        |case, reach| {
            let reset = case.draw(gs::integers::<i64>().min_value(1).max_value(i64::MAX - 1));
            let standing = draw_standing_refusal(case, reset);
            let dated = case.draw(gs::booleans());
            let other = if dated {
                let limit = case.draw(gs::sampled_from(vec![
                    Limit::OrdinaryQuotaReached,
                    Limit::ShortWindow,
                    Limit::WeeklyWindow,
                    Limit::RollingWindow,
                ]));
                dated_refusal(limit, reset)
            } else {
                draw_reading(case, reset)
            };
            assert!(has_unexplained_refusal(&standing));
            let pair = [&standing, &other];
            let spend = pair.iter().any(|q| q.spend_control_reached == Some(true));
            let workspace = pair.iter().any(|q| {
                matches!(
                    q.rate_limit_reached_type,
                    Some(Limit::AccountQuota | Limit::SpendLimit | Limit::ModelBucket)
                )
            });
            let (expected, label) = if spend {
                (Err(Reason::SpendControlReached), "spend control")
            } else if workspace {
                (Err(Reason::RateLimitReached), "workspace")
            } else {
                (Ok(CapacityTier::CreditReserve), "paid")
            };
            for (first, second, order) in [
                (&standing, &other, "standing first"),
                (&other, &standing, "standing second"),
            ] {
                let old = ProfileQuotaHealth {
                    credits_availability: Some(CreditsSummary::Unlimited),
                    ..first.clone()
                };
                let (merged, _) = merge_quota_health(Some(&old), second, Kind::SparseIncremental);
                assert_eq!(merged.reset_at_ms, None);
                assert!(has_unexplained_refusal(&merged));
                assert_eq!(account_block(&merged), AccountBlock::Untimed);
                for now in [reset, i64::MAX] {
                    assert_eq!(
                        selected_tier(&merged, Disallow, now),
                        Err(expected.err().unwrap_or(Reason::CreditsBlockedByPolicy))
                    );
                    assert_eq!(selected_tier(&merged, Allow, now), expected);
                }
                reach.mark(order);
                reach.mark(label);
                if dated && !spend && !workspace {
                    assert_eq!(
                        merged.rate_limit_reached_type,
                        Some(Limit::UntimedOrdinaryQuota)
                    );
                    reach.mark("dated window");
                }
                if other.reset_at_ms.is_some() {
                    reach.mark("account deadline");
                }
                let healthy = healthy_read();
                let (cleared, effects) =
                    merge_quota_health(Some(&merged), &healthy, Kind::AuthoritativeFull);
                assert_eq!(cleared, healthy);
                assert!(effects.is_empty());
                assert_eq!(account_block(&cleared), AccountBlock::Open);
                assert_eq!(
                    selected_tier(&cleared, Disallow, reset),
                    Ok(CapacityTier::Normal)
                );
                reach.mark("full recovery");
            }
        },
    );
}

#[test]
fn only_an_explained_full_read_with_spending_clear_can_replace_workspace_limits() {
    for kind in [Kind::SparseIncremental, Kind::AuthoritativeFull] {
        for reset_at_ms in [None, Some(900)] {
            for limit in [Limit::AccountQuota, Limit::SpendLimit, Limit::ModelBucket] {
                for old_spend in [true, false] {
                    let old = ProfileQuotaHealth {
                        rate_limit_reached_type: Some(limit),
                        spend_control_reached: Some(old_spend),
                        reset_at_ms,
                        ..Default::default()
                    };
                    for spend in [None, Some(true), Some(false)] {
                        for incoming_limit in [
                            Limit::ShortWindow,
                            Limit::OrdinaryQuotaReached,
                            Limit::UntimedOrdinaryQuota,
                        ] {
                            let incoming = ProfileQuotaHealth {
                                spend_control_reached: spend,
                                credits_availability: Some(CreditsSummary::Unlimited),
                                ..dated_refusal(incoming_limit, 300)
                            };
                            let (merged, _) = merge_quota_health(Some(&old), &incoming, kind);
                            if kind == Kind::AuthoritativeFull
                                && spend == Some(false)
                                && incoming_limit != Limit::UntimedOrdinaryQuota
                            {
                                assert_eq!(merged, incoming);
                                assert_eq!(account_block(&merged), AccountBlock::Until(300));
                                assert_eq!(
                                    selected_tier(&merged, Allow, 100),
                                    Ok(CapacityTier::CreditReserve)
                                );
                                assert!(selected_tier(&merged, Disallow, 300).is_ok());
                            } else {
                                assert_eq!(merged.rate_limit_reached_type, Some(limit));
                                assert_eq!(
                                    selected_tier(&merged, Allow, 100),
                                    Err(if old_spend || spend == Some(true) {
                                        Reason::SpendControlReached
                                    } else {
                                        Reason::RateLimitReached
                                    })
                                );
                                assert!(selected_tier(&merged, Allow, 300).is_err());
                            }
                        }
                    }
                }
            }
        }
    }
}
