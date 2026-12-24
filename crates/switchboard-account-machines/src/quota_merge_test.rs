use super::*;
use crate::test_support::campaign;
use QuotaUpdateKind as Kind;
use hegel::generators as gs;
use switchboard_account_contracts::{BucketQuotaHealth, RateLimitReachedType};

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
    use switchboard_account_contracts::{
        CreditBalance, CreditUsagePolicy, CreditsSummary, ProfileIneligibilityReason,
    };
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
        Err(ProfileIneligibilityReason::CreditsBlockedByPolicy)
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
