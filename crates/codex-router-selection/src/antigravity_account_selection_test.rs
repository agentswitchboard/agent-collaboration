use super::{
    AccountEligibility, AccountQuotaSnapshot, Candidate, Capacity, ExhaustionMark,
    FamilyQuotaReading, ModelFamily, QuotaWindowBucket, SelectionError, family_capacity,
    select_antigravity_account,
};
use central_engine_test_support::reach::ReachTracker;
use chrono::{DateTime, TimeDelta};
use hegel::generators as gs;

#[test]
fn idle_create_precedes_quota_and_occupied_profiles_are_never_overbooked() {
    const SEED: u64 = 0xa671;
    eprintln!("selection seed={SEED:#x}");
    let mut reach = ReachTracker::new(&[
        "idle lower",
        "all busy",
        "exhausted",
        "disabled",
        "mark",
        "expiry",
        "other family",
        "no eligible",
        "weekly zero short disabled",
        "weekly zero short positive",
        "healthy windows",
        "older read",
        "newer positive",
        "past reset",
        "gemini isolated",
        "third party isolated",
        "balanced",
        "load wins",
        "identity wins",
    ]);
    hegel::Hegel::new(|case| {
        let now = DateTime::from_timestamp(1000, 0).unwrap();
        let weekly = case.draw(gs::integers::<u8>().max_value(10));
        let short = case.draw(gs::integers::<u8>().max_value(10));
        let weekly_disabled = case.draw(gs::booleans());
        let five_hour_disabled = case.draw(gs::booleans());
        let bucket = |f: u8, window: &str, disabled: bool| QuotaWindowBucket {
            id: format!("gemini-{window}"),
            window: window.into(),
            remaining_fraction: f64::from(f) / 10.,
            reset_at: None,
            disabled,
        };
        let snapshot = AccountQuotaSnapshot {
            read_at: now
                - TimeDelta::seconds(case.draw(gs::integers::<i64>().min_value(0).max_value(240))),
            gemini: FamilyQuotaReading::Known(vec![
                bucket(weekly, "weekly", weekly_disabled),
                bucket(short, "5h", five_hour_disabled),
            ]),
            third_party: FamilyQuotaReading::Unknown,
        };
        let expected = match (weekly_disabled, five_hour_disabled) {
            (true, true) => Capacity::Unknown,
            (false, _) if weekly == 0 => Capacity::Exhausted(None),
            (_, false) if short == 0 => Capacity::Exhausted(None),
            (false, false) => Capacity::Known(f64::from(weekly.min(short)) / 10.),
            (false, true) => Capacity::Known(f64::from(weekly) / 10.),
            (true, false) => Capacity::Known(f64::from(short) / 10.),
        };
        let current = family_capacity(Some(&snapshot), None, ModelFamily::Gemini, now);
        assert_eq!(current, expected);
        match (weekly_disabled, weekly, five_hour_disabled, short) {
            (false, 0, true, _) => reach.mark("weekly zero short disabled"),
            (false, 0, false, 1..) => reach.mark("weekly zero short positive"),
            (false, 1.., false, 1..) => reach.mark("healthy windows"),
            _ => {}
        }
        if weekly_disabled && five_hour_disabled {
            reach.mark("disabled");
        }
        if matches!(current, Capacity::Exhausted(_)) {
            reach.mark("exhausted");
        }
        assert_eq!(
            family_capacity(Some(&snapshot), None, ModelFamily::ThirdParty, now),
            Capacity::Unknown
        );
        reach.mark("other family");
        let reset = now + TimeDelta::seconds(20);
        let mark = ExhaustionMark {
            observed_at: now,
            reset_at: Some(reset),
        };
        assert_eq!(
            family_capacity(Some(&snapshot), Some(mark), ModelFamily::Gemini, now),
            Capacity::Exhausted(Some(reset))
        );
        reach.mark("mark");
        assert_eq!(
            family_capacity(Some(&snapshot), Some(mark), ModelFamily::Gemini, reset),
            expected
        );
        reach.mark("expiry");
        compare_observation_times(&case, &mut reach);
        compare_balanced_assignments(&case, &mut reach);
        let candidate = |account_id, quota, create_in_flight| Candidate {
            account_id,
            eligibility: AccountEligibility::Available(quota),
            live_sessions: 0,
            create_in_flight,
        };
        let busy = case.draw(gs::booleans());
        let result = select_antigravity_account(&[
            candidate(1, Capacity::Known(0.9), true),
            candidate(2, Capacity::Known(0.8), busy),
        ]);
        if busy {
            assert_eq!(result, Err(SelectionError::AllEligibleAccountsCreating));
            reach.mark("all busy");
        } else {
            assert_eq!(result, Ok(2));
            reach.mark("idle lower");
        }
        if matches!(expected, Capacity::Exhausted(_)) {
            assert!(matches!(
                select_antigravity_account(&[candidate(0, current, false)]),
                Err(SelectionError::NoEligibleAccount(_))
            ));
            reach.mark("no eligible");
        }
    })
    .settings(hegel::Settings::new().test_cases(1024).seed(Some(SEED)))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}

fn compare_observation_times(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let now = DateTime::from_timestamp(2000, 0).unwrap();
    let age = case.draw(gs::integers::<i64>().min_value(0).max_value(240));
    let read_at = now - TimeDelta::seconds(age);
    let observed_at = now - TimeDelta::seconds(120);
    let reset = now + TimeDelta::seconds(20);
    let mark = ExhaustionMark {
        observed_at,
        reset_at: Some(reset),
    };
    let known = |id: &str, remaining_fraction: f64| {
        FamilyQuotaReading::Known(vec![QuotaWindowBucket {
            id: id.to_owned(),
            window: "weekly".to_owned(),
            remaining_fraction,
            reset_at: None,
            disabled: false,
        }])
    };
    let snapshot = AccountQuotaSnapshot {
        read_at,
        gemini: known("gemini-weekly", 0.8),
        third_party: known("3p-weekly", 0.6),
    };
    for (family, positive, other, other_positive, label) in [
        (
            ModelFamily::Gemini,
            0.8,
            ModelFamily::ThirdParty,
            0.6,
            "gemini isolated",
        ),
        (
            ModelFamily::ThirdParty,
            0.6,
            ModelFamily::Gemini,
            0.8,
            "third party isolated",
        ),
    ] {
        let actual = family_capacity(Some(&snapshot), Some(mark), family, now);
        if read_at > observed_at {
            assert_eq!(actual, Capacity::Known(positive));
            reach.mark("newer positive");
        } else {
            assert_eq!(actual, Capacity::Exhausted(Some(reset)));
            if read_at < observed_at {
                reach.mark("older read");
            }
            assert_eq!(
                family_capacity(Some(&snapshot), None, other, now),
                Capacity::Known(other_positive)
            );
            reach.mark(label);
            assert_eq!(
                family_capacity(
                    Some(&snapshot),
                    Some(mark),
                    family,
                    reset + TimeDelta::seconds(1)
                ),
                Capacity::Known(positive)
            );
            reach.mark("past reset");
        }
    }
}

fn compare_balanced_assignments(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let k = usize::from(case.draw(gs::integers::<u8>().min_value(3).max_value(8)));
    let n = usize::from(case.draw(gs::integers::<u8>().min_value(9).max_value(64)));
    let mut candidates = (0..k)
        .rev()
        .map(|account_id| Candidate {
            account_id,
            eligibility: AccountEligibility::Available(Capacity::Known(0.75)),
            live_sessions: usize::from(case.draw(gs::integers::<u8>().max_value(6))),
            create_in_flight: false,
        })
        .collect::<Vec<_>>();
    let best = candidates
        .iter()
        .map(|c| (c.live_sessions, c.account_id))
        .min()
        .unwrap();
    assert_eq!(select_antigravity_account(&candidates), Ok(best.1));
    if best.1 != 0 && candidates[k - 1].live_sessions > best.0 {
        reach.mark("load wins");
    }
    let base = usize::from(case.draw(gs::integers::<u8>().max_value(8)));
    for c in &mut candidates {
        c.live_sessions = base;
    }
    for assigned in 0..n {
        let winner = select_antigravity_account(&candidates).unwrap();
        assert_eq!(winner, assigned % k);
        if assigned == 0 {
            reach.mark("identity wins");
        }
        candidates[k - 1 - winner].live_sessions += 1;
    }
    for c in candidates {
        assert_eq!(
            c.live_sessions,
            base + n / k + usize::from(c.account_id < n % k)
        );
    }
    reach.mark("balanced");
}
