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
    let mut reach = ReachTracker::new(&[
        "idle lower",
        "all busy",
        "exhausted",
        "disabled",
        "mark",
        "expiry",
        "other family",
        "no eligible",
    ]);
    hegel::Hegel::new(|case| {
        let now = DateTime::from_timestamp(1000, 0).unwrap();
        let weekly = case.draw(gs::integers::<u8>().max_value(10));
        let short = case.draw(gs::integers::<u8>().max_value(10));
        let disabled = case.draw(gs::booleans());
        let bucket = |f: u8, window: &str| QuotaWindowBucket {
            id: format!("gemini-{window}"),
            window: window.into(),
            remaining_fraction: f64::from(f) / 10.,
            reset_at: None,
            disabled,
        };
        let snapshot = AccountQuotaSnapshot {
            read_at: now,
            gemini: FamilyQuotaReading::Known(vec![bucket(weekly, "weekly"), bucket(short, "5h")]),
            third_party: FamilyQuotaReading::Unknown,
        };
        let expected = if disabled {
            Capacity::Unknown
        } else if weekly.min(short) == 0 {
            Capacity::Exhausted(None)
        } else {
            Capacity::Known(f64::from(weekly.min(short)) / 10.)
        };
        let current = family_capacity(Some(&snapshot), None, ModelFamily::Gemini, now);
        assert_eq!(current, expected);
        if disabled {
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
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
