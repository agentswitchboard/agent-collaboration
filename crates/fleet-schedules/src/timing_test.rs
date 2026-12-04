use super::{first_due, set_automation_refusal, valid_rule};
use chrono::{DateTime, Utc};
use fleet_timer_policy::lifetime_end;
use workspace_model::Timestamp;
use workspace_model::automation_timing::TimingRule;

fn timestamp(value: &str) -> Timestamp {
    DateTime::parse_from_rfc3339(value)
        .unwrap()
        .with_timezone(&Utc)
}

#[test]
fn relative_first_due_uses_the_aligned_anchor() {
    let now = timestamp("2026-11-14T12:02:00Z");
    let interval = TimingRule::Interval { seconds: 300 };
    let after = TimingRule::After { seconds: 300 };
    assert_eq!(
        first_due(&interval, now).unwrap(),
        Some(timestamp("2026-11-14T12:05:00Z"))
    );
    assert_eq!(
        first_due(&after, now).unwrap(),
        Some(timestamp("2026-11-14T12:10:00Z"))
    );
    assert_eq!(lifetime_end(now), Some(timestamp("2026-11-21T12:02:00Z")));
}

#[test]
fn cron_checks_every_selected_minute_and_utc_occurrences() {
    let now = timestamp("2026-11-14T12:02:00Z");
    let expiry = timestamp("2026-11-21T12:02:00Z");
    let good = TimingRule::Cron {
        expression: "0,5,10-20/5 * * * *".into(),
        timezone: "UTC".into(),
    };
    let bad = TimingRule::Cron {
        expression: "0,5,11 * * * *".into(),
        timezone: "UTC".into(),
    };
    assert!(valid_rule(&good, now, expiry).unwrap());
    assert!(!valid_rule(&bad, now, expiry).unwrap());
    let nepal = TimingRule::Cron {
        expression: "*/5 * * * *".into(),
        timezone: "Asia/Kathmandu".into(),
    };
    assert!(valid_rule(&nepal, now, expiry).unwrap());
}

#[test]
fn a_new_york_cron_across_the_spring_gap_is_admitted_on_the_grid() {
    // Arrange: admitted the day before New York's 2027 spring gap, when local
    // 02:00 EST jumps to 03:00 EDT.
    let now = timestamp("2027-03-13T12:02:00Z");
    let expiry = lifetime_end(now).unwrap();
    let rule = TimingRule::Cron {
        expression: "30 2 * * *".into(),
        timezone: "America/New_York".into(),
    };

    // Act
    let first = first_due(&rule, now).unwrap();

    // Assert: the skipped 02:30 runs as the gap ends; every later 02:30 EDT, and
    // the whole seven-day lifetime, stays on the five-minute grid.
    assert_eq!(
        first,
        Some(timestamp("2027-03-14T07:00:00Z")),
        "the skipped 02:30 did not run as the spring gap ended"
    );
    assert_eq!(
        rule.next_due(now, first).unwrap(),
        Some(timestamp("2027-03-15T06:30:00Z")),
        "the day after the gap is not 02:30 EDT"
    );
    assert!(valid_rule(&rule, now, expiry).unwrap());
    assert!(set_automation_refusal(&rule, now).is_none());
}
