use super::*;
use crate::test_support::campaign;
use AccountHarnessKind as Harness;
use hegel::generators as gs;
use switchboard_account_contracts::{BucketQuotaHealth, QuotaWindow, RateLimitReachedType};

fn person(seed: u32) -> PersonId {
    let id = uuid::Builder::from_unix_timestamp_millis(u64::from(seed), &[0xab; 10]).into_uuid();
    id.to_string().parse().unwrap()
}

fn candidate(owner: &PersonId, index: u8, used: u8) -> SelectionCandidate {
    SelectionCandidate {
        profile_id: AccountProfileId::new_v7(u64::from(index), [index; 10]),
        label: ProfileLabel::try_from(index.to_string()).unwrap(),
        harness: Harness::Codex,
        credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        load_snapshot: Default::default(),
        run_rate: Default::default(),
        owner_person_id: owner.clone(),
        auth_method: HarnessAuthMethod::OAuth,
        admin_status: ProfileAdminStatus::Enabled,
        principal: PrincipalHealth::Authenticated,
        runtime_alive: true,
        cooldown_until_ms: None,
        quota_unavailable: false,
        quota: Some(ProfileQuotaHealth {
            windows: vec![QuotaWindow::from_minutes(300, used, None).unwrap()],
            ..Default::default()
        }),
    }
}

fn request(case: &hegel::TestCase) -> (PersonId, String) {
    let requester = person(case.draw(gs::integers::<u32>()));
    let limit = format!("model-{}", case.draw(gs::integers::<u16>()));
    (requester, limit)
}

#[test]
fn enabled_accounts_balance_in_stable_order_and_keep_pins() {
    campaign(
        &[
            "tie",
            "lower",
            "unknown",
            "api_key",
            "failover",
            "pinned",
            "draining_blocked",
        ],
        |case, reach| {
            let (owner, limit) = request(case);
            let used = case.draw(gs::integers::<u8>().min_value(1).max_value(99));
            let mut a = candidate(&owner, 1, used);
            let b = candidate(&owner, 2, used);
            let select = |a: &SelectionCandidate| {
                select_for_new_session(
                    Harness::Codex,
                    &[b.clone(), a.clone()],
                    owner.clone(),
                    1,
                    Some(&limit),
                    &mut WeightedDeficitSelector::default(),
                )
            };
            assert_eq!(select(&a), Ok(a.profile_id));
            reach.mark("tie");
            a = candidate(&owner, 1, used.saturating_add(1).min(99));
            if used < 99 {
                assert_eq!(select(&a), Ok(b.profile_id));
                reach.mark("lower");
            }
            a.quota = None;
            assert_eq!(select(&a), Ok(b.profile_id));
            reach.mark("unknown");
            a = candidate(&owner, 1, 0);
            a.auth_method = HarnessAuthMethod::ApiKey;
            assert_eq!(select(&a), Ok(a.profile_id));
            reach.mark("api_key");
            a.runtime_alive = false;
            assert_eq!(select(&a), Ok(b.profile_id));
            reach.mark("failover");
            a.runtime_alive = true;
            a.admin_status = ProfileAdminStatus::Draining;
            a.quota = Some(ProfileQuotaHealth {
                ordinary_usage_allowed: Some(false),
                ..Default::default()
            });
            assert_eq!(
                evaluate_candidate(Harness::Codex, &a, &owner, 1, None),
                Err(Reason::Draining)
            );
            reach.mark("draining_blocked");
            assert_eq!(acquire_pinned_profile(&a, owner), Ok(a.profile_id));
            reach.mark("pinned");
        },
    );
}
#[test]
fn all_candidates_receive_reasons_and_pins_enforce_their_own_fences() {
    campaign(
        &[
            "disabled",
            "retired",
            "draining",
            "signed_out",
            "reauth",
            "mismatch",
            "unavailable",
            "quota_unavailable",
            "runtime",
            "cross_person",
            "ordinary",
            "spend",
            "rate",
            "window",
            "bucket",
            "cooldown",
            "boundary",
            "draining_pin",
            "wrong_bucket",
            "harness",
            "floor",
        ],
        |case, reach| {
            let (requester, limit) = request(case);
            let select = |candidates: &[SelectionCandidate], at| {
                select_for_new_session(
                    Harness::Codex,
                    candidates,
                    requester.clone(),
                    at,
                    Some(&limit),
                    &mut WeightedDeficitSelector::default(),
                )
            };
            let now = case.draw(gs::integers::<i64>().min_value(0).max_value(1_000_000));
            let mut pool = Vec::new();
            let mut expected = BTreeMap::new();
            let mut labels = Vec::new();
            for index in 0..18 {
                let mut c = candidate(
                    &requester,
                    index,
                    case.draw(gs::integers::<u8>().max_value(99)),
                );
                let quota = c.quota.as_mut().unwrap();
                let (reason, label, blocks_pin) = match index {
                    0 => {
                        c.admin_status = ProfileAdminStatus::Disabled;
                        (Reason::Disabled, "disabled", true)
                    }
                    1 => {
                        c.admin_status = ProfileAdminStatus::Retired;
                        (Reason::Retired, "retired", true)
                    }
                    2 => {
                        c.admin_status = ProfileAdminStatus::Draining;
                        (Reason::Draining, "draining", false)
                    }
                    3 => {
                        c.principal = PrincipalHealth::SignedOut;
                        (Reason::SignedOut, "signed_out", true)
                    }
                    4 => {
                        c.principal = PrincipalHealth::ReauthRequired;
                        (Reason::ReauthRequired, "reauth", true)
                    }
                    5 => {
                        c.principal = PrincipalHealth::PrincipalMismatch;
                        (Reason::PrincipalMismatch, "mismatch", true)
                    }
                    6 => {
                        c.runtime_alive = false;
                        (Reason::RuntimeUnhealthy, "runtime", true)
                    }
                    7 => {
                        c.owner_person_id = if requester == person(0) {
                            person(1)
                        } else {
                            person(0)
                        };
                        (Reason::OwnerMismatch, "cross_person", true)
                    }
                    8 => {
                        quota.ordinary_usage_allowed = Some(false);
                        (Reason::OrdinaryUsageDisallowed, "ordinary", false)
                    }
                    9 => {
                        quota.spend_control_reached = Some(true);
                        (Reason::SpendControlReached, "spend", false)
                    }
                    10 => {
                        quota.rate_limit_reached_type = Some(RateLimitReachedType::ModelBucket);
                        (Reason::RateLimitReached, "rate", false)
                    }
                    11 => {
                        let minutes = if case.draw(gs::booleans()) {
                            300
                        } else {
                            10080
                        };
                        quota.windows =
                            vec![QuotaWindow::from_minutes(minutes, 100, None).unwrap()];
                        (Reason::RateLimitReached, "window", false)
                    }
                    12 => {
                        quota.buckets.insert(
                            limit.clone(),
                            BucketQuotaHealth::new(limit.clone(), None, Some(0), None).unwrap(),
                        );
                        assert_eq!(
                            select_for_new_session(
                                Harness::Codex,
                                std::slice::from_ref(&c),
                                requester.clone(),
                                now,
                                Some(&format!("{limit}-other")),
                                &mut WeightedDeficitSelector::default()
                            ),
                            Ok(c.profile_id)
                        );
                        reach.mark("wrong_bucket");
                        (Reason::BucketExhausted, "bucket", false)
                    }
                    13 => {
                        c.principal = PrincipalHealth::Unavailable;
                        (Reason::AuthUnavailable, "unavailable", true)
                    }
                    14 => {
                        c.harness = Harness::Cursor;
                        (Reason::HarnessMismatch, "harness", false)
                    }
                    15 => {
                        c.weekly_quota_floor_bps =
                            Some(WeeklyQuotaFloorBps::try_from(1500).unwrap());
                        quota.windows =
                            vec![QuotaWindow::from_minutes(10080, 90, Some(now + 25)).unwrap()];
                        (Reason::BelowWeeklyQuotaFloor, "floor", false)
                    }
                    16 => {
                        c.quota = None;
                        c.weekly_quota_floor_bps = Some(WeeklyQuotaFloorBps::try_from(1).unwrap());
                        c.quota_unavailable = true;
                        (Reason::QuotaUnavailable, "quota_unavailable", false)
                    }
                    _ => {
                        c.cooldown_until_ms = Some(now + 1);
                        assert_eq!(select(std::slice::from_ref(&c), now + 1), Ok(c.profile_id));
                        reach.mark("boundary");
                        (Reason::CooldownActive, "cooldown", false)
                    }
                };
                let pin = acquire_pinned_profile(&c, requester.clone());
                if blocks_pin {
                    assert_eq!(
                        pin,
                        Err(PinnedProfileError {
                            profile_id: c.profile_id,
                            reason
                        })
                    );
                } else {
                    assert_eq!(pin, Ok(c.profile_id));
                    if reason == Reason::Draining {
                        reach.mark("draining_pin");
                    }
                }
                expected.insert(c.profile_id, reason);
                labels.push(label);
                pool.push(c);
            }
            pool.rotate_left(case.draw(gs::integers::<usize>().max_value(17)));
            let SelectionDetails {
                per_profile_reasons,
                per_profile_breakdowns,
                earliest_reset_at_ms,
                time_until_earliest_reset_ms,
                ..
            } = select(&pool, now).unwrap_err().details().unwrap().clone();
            assert_eq!(per_profile_reasons, expected);
            assert_eq!(per_profile_breakdowns.len(), pool.len());
            assert_eq!(earliest_reset_at_ms, Some(now + 1));
            assert_eq!(time_until_earliest_reset_ms, Some(1));
            // Without the cooling profile the weekly floor clears first.
            pool.retain(|profile| profile.cooldown_until_ms.is_none());
            let SelectionDetails {
                earliest_reset_at_ms,
                time_until_earliest_reset_ms,
                ..
            } = select(&pool, now).unwrap_err().details().unwrap().clone();
            assert_eq!(earliest_reset_at_ms, Some(now + 25));
            assert_eq!(time_until_earliest_reset_ms, Some(25));
            for label in labels {
                reach.mark(label);
            }
        },
    );
}

#[test]
fn reserves_follow_included_capacity_and_pressure_changes_the_pick() {
    campaign(
        &[
            "credit",
            "included",
            "included_exhausted",
            "healthy_credit",
            "credit_floor",
            "pressure",
            "rate",
            "cross_provider",
        ],
        |case, reach| {
            let (owner, _) = request(case);
            let used = case.draw(gs::integers::<u8>().max_value(98));
            let mut a = candidate(&owner, 1, used);
            let mut b = candidate(&owner, 2, used);
            let select = |a: &SelectionCandidate, b: &SelectionCandidate| {
                select_for_new_session(
                    Harness::Codex,
                    &[a.clone(), b.clone()],
                    owner.clone(),
                    0,
                    None,
                    &mut WeightedDeficitSelector::default(),
                )
            };
            a.load_snapshot.in_flight_reservations = 1;
            assert_eq!(select(&a, &b), Ok(b.profile_id));
            reach.mark("pressure");
            a.load_snapshot.in_flight_reservations = 0;
            a.load_snapshot.run_rate_bps_per_hour = Some(1000);
            assert_eq!(select(&a, &b), Ok(b.profile_id));
            reach.mark("rate");
            b.quota.as_mut().unwrap().credits_unlimited = Some(true);
            assert_eq!(select(&a, &b), Ok(b.profile_id));
            reach.mark("healthy_credit");
            b.quota.as_mut().unwrap().windows =
                vec![QuotaWindow::from_minutes(300, 100, None).unwrap()];
            assert_eq!(
                quota_capacity(&b, 0, None),
                Err(Reason::CreditsBlockedByPolicy)
            );
            b.credit_usage_policy = CreditUsagePolicy::Allow;
            assert_eq!(select(&a, &b), Ok(a.profile_id));
            reach.mark("included");
            a.quota.as_mut().unwrap().windows =
                vec![QuotaWindow::from_minutes(300, 100, None).unwrap()];
            assert_eq!(select(&a, &b), Ok(b.profile_id));
            reach.mark("included_exhausted");
            a = candidate(&owner, 1, used);
            a.admin_status = ProfileAdminStatus::Draining;
            assert_eq!(select(&a, &b), Ok(b.profile_id));
            reach.mark("credit");
            b.weekly_quota_floor_bps = Some(WeeklyQuotaFloorBps::try_from(1500).unwrap());
            assert_eq!(
                quota_capacity(&b, 0, None),
                Err(Reason::BelowWeeklyQuotaFloor)
            );
            b.quota.as_mut().unwrap().windows =
                vec![QuotaWindow::from_minutes(10080, 90, None).unwrap()];
            assert_eq!(
                quota_capacity(&b, 0, None),
                Err(Reason::BelowWeeklyQuotaFloor)
            );
            assert!(select(&a, &b).is_err());
            reach.mark("credit_floor");
            b.harness = Harness::Claude;
            b.weekly_quota_floor_bps = None;
            assert!(select(&a, &b).is_err());
            reach.mark("cross_provider");
        },
    );
}

#[test]
fn reset_time_excludes_foreign_and_closed_profiles_but_keeps_their_reasons() {
    let owner = person(1);
    let exhausted = |index, reset| {
        let mut profile = candidate(&owner, index, 100);
        profile.quota.as_mut().unwrap().windows[0].resets_at_ms = Some(reset);
        profile
    };
    let mut pool = [
        exhausted(1, 101),
        exhausted(2, 102),
        exhausted(3, 103),
        exhausted(4, 104),
        exhausted(5, 200),
    ];
    pool[0].harness = Harness::Claude;
    pool[1].owner_person_id = person(2);
    pool[2].admin_status = ProfileAdminStatus::Disabled;
    pool[3].admin_status = ProfileAdminStatus::Retired;
    for (count, expected) in [(5, Some(200)), (4, None)] {
        let SelectionDetails {
            per_profile_reasons,
            earliest_reset_at_ms,
            time_until_earliest_reset_ms,
            ..
        } = select_for_new_session(
            Harness::Codex,
            &pool[..count],
            owner.clone(),
            100,
            None,
            &mut WeightedDeficitSelector::default(),
        )
        .unwrap_err()
        .details()
        .unwrap()
        .clone();
        assert_eq!(per_profile_reasons.len(), count);
        for (profile, reason) in pool[..count].iter().zip([
            Reason::HarnessMismatch,
            Reason::OwnerMismatch,
            Reason::Disabled,
            Reason::Retired,
            Reason::RateLimitReached,
        ]) {
            assert_eq!(per_profile_reasons[&profile.profile_id], reason);
        }
        assert_eq!(earliest_reset_at_ms, expected);
        assert_eq!(time_until_earliest_reset_ms, expected.map(|at| at - 100));
    }
}

#[test]
fn pinned_credit_policy_depends_on_exhaustion_even_with_a_weekly_floor() {
    use switchboard_account_contracts::{CreditBalance, CreditsSummary};

    let mut profile = candidate(&person(1), 1, 0);
    profile.weekly_quota_floor_bps = Some(WeeklyQuotaFloorBps::try_from(500).unwrap());
    let window = |minutes, used| QuotaWindow::from_minutes(minutes, used, Some(200)).unwrap();
    let paid = CreditsSummary::Limited {
        balance: CreditBalance::new("58395").unwrap(),
    };
    for windows in [
        vec![window(10_080, 100)],
        vec![window(300, 100)],
        vec![
            window(300, 100),
            QuotaWindow::from_minutes(10_080, 100, Some(100)).unwrap(),
        ],
    ] {
        let exhausted = ProfileQuotaHealth {
            windows,
            credits_availability: Some(paid.clone()),
            ..Default::default()
        };
        profile.quota = Some(exhausted.clone());
        assert_eq!(
            quota_capacity(&profile, 100, None),
            Err(Reason::BelowWeeklyQuotaFloor)
        );
        assert!(pinned_credits_blocked_by_policy(&profile, 100));
        assert!(!pinned_credits_blocked_by_policy(&profile, 200));
        profile.credit_usage_policy = CreditUsagePolicy::Allow;
        assert!(!pinned_credits_blocked_by_policy(&profile, 100));
        profile.credit_usage_policy = CreditUsagePolicy::Disallow;

        for credits in [
            CreditsSummary::None,
            CreditsSummary::Limited {
                balance: CreditBalance::new("0").unwrap(),
            },
        ] {
            profile.quota = Some(ProfileQuotaHealth {
                credits_availability: Some(credits),
                ..exhausted.clone()
            });
            assert!(!pinned_credits_blocked_by_policy(&profile, 100));
        }
        for limit in [
            RateLimitReachedType::SpendLimit,
            RateLimitReachedType::AccountQuota,
            RateLimitReachedType::ModelBucket,
        ] {
            profile.quota = Some(ProfileQuotaHealth {
                rate_limit_reached_type: Some(limit),
                ..exhausted.clone()
            });
            assert!(!pinned_credits_blocked_by_policy(&profile, 100));
        }
        profile.quota = Some(ProfileQuotaHealth {
            spend_control_reached: Some(true),
            ..exhausted
        });
        assert!(!pinned_credits_blocked_by_policy(&profile, 100));
    }

    profile.quota = Some(ProfileQuotaHealth {
        windows: vec![window(10_080, 97), window(300, 10)],
        credits_availability: Some(paid),
        ..Default::default()
    });
    assert_eq!(
        quota_capacity(&profile, 100, None),
        Err(Reason::BelowWeeklyQuotaFloor)
    );
    assert!(!pinned_credits_blocked_by_policy(&profile, 100));
}

#[test]
fn countdown_uses_only_future_blocking_windows_and_the_requested_bucket() {
    let mut profile = candidate(&person(1), 1, 0);
    profile.weekly_quota_floor_bps = Some(WeeklyQuotaFloorBps::try_from(500).unwrap());
    profile.quota = Some(ProfileQuotaHealth {
        windows: vec![
            QuotaWindow::from_minutes(300, 10, Some(200)).unwrap(),
            QuotaWindow::from_minutes(10080, 95, Some(500)).unwrap(),
            QuotaWindow::from_minutes(600, 100, Some(100)).unwrap(),
        ],
        reset_at_ms: Some(120),
        buckets: [("open", 50, 110), ("closed", 100, 300)]
            .map(|(id, used, reset)| {
                (
                    id.to_owned(),
                    BucketQuotaHealth::new(id.to_owned(), Some(used), None, Some(reset)).unwrap(),
                )
            })
            .into(),
        ..Default::default()
    });
    assert_eq!(
        profile.earliest_blocking_reset(Some("open"), 100),
        Some(500)
    );
    assert_eq!(
        profile.earliest_blocking_reset(Some("closed"), 100),
        Some(500)
    );
    assert_eq!(
        profile.earliest_blocking_reset(Some("closed"), 300),
        Some(500)
    );
    assert_eq!(profile.earliest_blocking_reset(None, 500), None);
    profile.quota.as_mut().unwrap().spend_control_reached = Some(true);
    assert_eq!(profile.earliest_blocking_reset(None, 100), Some(500));
}

fn floor_blocked(owner: &PersonId, index: u8, deadline: i64) -> SelectionCandidate {
    let mut profile = candidate(owner, index, 100);
    profile.weekly_quota_floor_bps = Some(WeeklyQuotaFloorBps::try_from(500).unwrap());
    profile.quota.as_mut().unwrap().windows = vec![
        QuotaWindow::from_minutes(300, 100, Some(300)).unwrap(),
        QuotaWindow::from_minutes(10080, 95, Some(deadline)).unwrap(),
    ];
    profile
}

#[test]
fn last_profile_block_at_500_outlasts_short_window_at_300() {
    let profile = floor_blocked(&person(1), 1, 500);
    assert_eq!(profile.earliest_blocking_reset(None, 100), Some(500));
    assert_eq!(
        quota_capacity(&profile, 499, None),
        Err(Reason::BelowWeeklyQuotaFloor)
    );
    assert!(quota_capacity(&profile, 500, None).is_ok());
}

#[test]
fn pool_recovers_at_500_even_when_second_profile_waits_until_900() {
    let owner = person(1);
    let pool = [floor_blocked(&owner, 1, 500), floor_blocked(&owner, 2, 900)];
    let SelectionDetails {
        earliest_reset_at_ms,
        time_until_earliest_reset_ms,
        ..
    } = select_for_new_session(
        Harness::Codex,
        &pool,
        owner,
        100,
        None,
        &mut WeightedDeficitSelector::default(),
    )
    .unwrap_err()
    .details()
    .unwrap()
    .clone();
    assert_eq!(
        (earliest_reset_at_ms, time_until_earliest_reset_ms),
        (Some(500), Some(400))
    );
}

#[test]
fn untimed_refusal_outlasts_a_dated_window() {
    let mut profile = candidate(&person(1), 1, 100);
    let quota = profile.quota.as_mut().unwrap();
    quota.ordinary_usage_allowed = Some(false);
    quota.windows[0].resets_at_ms = Some(300);
    assert_eq!(profile.earliest_blocking_reset(None, 100), None);
}

#[test]
fn countdown_matches_first_usable_instant() {
    campaign(
        &[
            "undated bucket",
            "undated floor",
            "allow credits",
            "mixed causes",
            "cooldown",
            "untimed refusal with dated window",
            "non_quota_block",
            "workspace",
            "paid bypass",
        ],
        |case, reach| {
            let now = case.draw(gs::integers::<i64>().min_value(1).max_value(1_000_000));
            let deadline = || {
                case.draw(
                    gs::integers::<i64>()
                        .min_value(now + 1)
                        .max_value(now + 1000),
                )
            };
            let short = deadline();
            let other = deadline();
            let last = deadline();
            // Walk each boundary in the generated history. Only these instants
            // can change usability. The model uses the drawn facts, never selection.
            for label in [
                "undated bucket",
                "undated floor",
                "allow credits",
                "mixed causes",
                "cooldown",
                "untimed refusal with dated window",
                "non_quota_block",
                "workspace",
                "paid bypass",
            ] {
                let mut profile = candidate(&person(1), 1, 100);
                let mut quota = profile.quota.take().unwrap();
                quota.windows[0].resets_at_ms = Some(short);
                let paid = matches!(label, "allow credits" | "paid bypass" | "workspace");
                if paid {
                    profile.credit_usage_policy = CreditUsagePolicy::Allow;
                    quota.credits_unlimited = Some(true);
                }
                let cooldown = matches!(label, "cooldown" | "mixed causes" | "allow credits");
                profile.cooldown_until_ms = cooldown.then_some(last);
                let floor = matches!(label, "undated floor" | "mixed causes");
                if floor {
                    profile.weekly_quota_floor_bps =
                        Some(WeeklyQuotaFloorBps::try_from(500).unwrap());
                    quota.windows.push(
                        QuotaWindow::from_minutes(
                            10080,
                            95,
                            (label == "mixed causes").then_some(other),
                        )
                        .unwrap(),
                    );
                }
                let bucket = matches!(label, "undated bucket" | "mixed causes" | "allow credits");
                if bucket {
                    quota.buckets.insert(
                        "model".into(),
                        BucketQuotaHealth::new(
                            "model".into(),
                            Some(100),
                            None,
                            (label != "undated bucket").then_some(other),
                        )
                        .unwrap(),
                    );
                }
                match label {
                    "untimed refusal with dated window" | "paid bypass" => {
                        quota.ordinary_usage_allowed = Some(false)
                    }
                    "workspace" => {
                        quota.rate_limit_reached_type = Some(RateLimitReachedType::SpendLimit);
                        quota.reset_at_ms = Some(other);
                    }
                    "non_quota_block" => match case.draw(gs::integers::<u8>().max_value(5)) {
                        0 => profile.admin_status = ProfileAdminStatus::Draining,
                        1 => profile.admin_status = ProfileAdminStatus::Disabled,
                        2 => profile.admin_status = ProfileAdminStatus::Retired,
                        3 => profile.principal = PrincipalHealth::SignedOut,
                        4 => profile.runtime_alive = false,
                        _ => profile.principal = PrincipalHealth::Unavailable,
                    },
                    _ => {}
                }
                profile.quota = Some(quota);
                let usable = |at| {
                    !matches!(
                        label,
                        "undated floor"
                            | "undated bucket"
                            | "non_quota_block"
                            | "untimed refusal with dated window"
                    ) && (paid || at >= short)
                        && (label != "workspace" || (at >= short && at >= other))
                        && (!cooldown || at >= last)
                        && (!(floor || bucket) || at >= other)
                };
                let expected = if usable(now) {
                    None
                } else {
                    [short, other, last]
                        .into_iter()
                        .filter(|&at| usable(at))
                        .min()
                };
                assert_eq!(
                    profile.earliest_blocking_reset(Some("model"), now),
                    expected,
                    "{label}: {profile:?}"
                );
                reach.mark(label);
            }
        },
    );
}

#[test]
fn a_family_refusal_does_not_spend_the_other_familys_quota() {
    let owner = person(1);
    for (empty, healthy) in [("Gemini", "third-party"), ("third-party", "Gemini")] {
        let mut account = candidate(&owner, 1, 0);
        account.harness = Harness::Antigravity;
        let quota = account.quota.as_mut().unwrap();
        for (family, name) in [("Gemini", "gemini-weekly"), ("third-party", "3p-weekly")] {
            let window = QuotaWindow::from_minutes(
                10_080,
                if family == empty { 100 } else { 10 },
                Some(500),
            )
            .unwrap();
            quota.buckets.insert(
                name.into(),
                BucketQuotaHealth::from_window(name.into(), window),
            );
        }
        let capacity = |model| {
            let mut copy = account.clone();
            copy.select_model_family(model, 100);
            evaluate_candidate(Harness::Antigravity, &copy, &owner, 100, model)
        };
        assert!(capacity(Some(empty)).is_err());
        assert!(capacity(Some(healthy)).is_ok());
        assert_eq!(capacity(None).is_ok(), healthy == "Gemini");
    }
}

#[test]
fn usage_rank_and_weekly_floor_cover_the_entire_basis_point_range() {
    campaign(
        &["known", "unknown", "credits", "floor", "above", "boundary"],
        |case, reach| {
            let owner = person(1);
            let mut known = candidate(&owner, 1, 99);
            let mut unknown = candidate(&owner, 2, 0);
            unknown.quota = None;
            unknown.quota_unavailable = true;
            let mut credit = candidate(&owner, 3, 100);
            credit.credit_usage_policy = CreditUsagePolicy::Allow;
            credit.quota.as_mut().unwrap().credits_unlimited = Some(true);
            let select = |pool: &[SelectionCandidate]| {
                select_for_new_session(
                    Harness::Codex,
                    pool,
                    owner.clone(),
                    1,
                    None,
                    &mut WeightedDeficitSelector::default(),
                )
            };
            assert_eq!(
                select(&[unknown.clone(), credit.clone(), known.clone()]),
                Ok(known.profile_id)
            );
            reach.mark("known");
            assert_eq!(
                select(&[credit.clone(), unknown.clone()]),
                Ok(unknown.profile_id)
            );
            reach.mark("unknown");
            assert_eq!(select(&[credit.clone()]), Ok(credit.profile_id));
            reach.mark("credits");
            let floor = case.draw(gs::integers::<u16>().min_value(1).max_value(10_000));
            known.weekly_quota_floor_bps = Some(WeeklyQuotaFloorBps::try_from(floor).unwrap());
            unknown.weekly_quota_floor_bps = known.weekly_quota_floor_bps;
            assert_eq!(
                evaluate_candidate(Harness::Codex, &unknown, &owner, 1, None),
                Err(Reason::QuotaUnavailable)
            );
            let remaining = u32::from(floor);
            let mut check = |bps| {
                known.quota.as_mut().unwrap().windows = vec![
                    QuotaWindow::new(10080, QuotaWindowKind::Weekly, 0, bps, Some(100)).unwrap(),
                ];
                evaluate_candidate(Harness::Codex, &known, &owner, 1, None)
            };
            assert_eq!(check(remaining), Err(Reason::BelowWeeklyQuotaFloor));
            reach.mark("floor");
            if remaining < 10_000 {
                assert!(check(remaining + 1).is_ok());
                reach.mark("above");
            }
            assert!(WeeklyQuotaFloorBps::try_from(0).is_ok());
            assert!(WeeklyQuotaFloorBps::try_from(10_000).is_ok());
            assert!(WeeklyQuotaFloorBps::try_from(10_001).is_err());
            reach.mark("boundary");
        },
    );
}
