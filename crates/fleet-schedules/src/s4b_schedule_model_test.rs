//! A stored or requested schedule decodes only in its exact shape: no unknown field, no
//! impossible combination of state and times, no out-of-bounds timeout.
use super::*;
use crate::s4b_test_fixtures::{at, five_minutely, until};
use serde_json::{Value, json};

fn stored(schedule: &ScheduleRecord) -> Value {
    serde_json::to_value(schedule).unwrap()
}

fn decode(value: Value) -> Result<ScheduleRecord, serde_json::Error> {
    serde_json::from_value(value)
}

#[test]
fn a_schedule_end_is_none_or_a_time_and_never_carries_another_field() {
    // Arrange
    let none = json!({"kind": "none"});
    let none_with_extra = json!({"kind": "none", "at": "2026-12-02T10:00:00Z"});
    let at_with_extra = json!({"kind": "at", "at": "2026-12-02T10:00:00Z", "extra": 1});
    let missing = json!({});

    // Act
    let decoded = [none, none_with_extra, at_with_extra, missing]
        .map(|value| serde_json::from_value::<ScheduleEnd>(value).ok());

    // Assert
    assert_eq!(
        decoded,
        [Some(ScheduleEnd::None {}), None, None, None],
        "only the exact shapes decode"
    );
    assert_eq!(
        serde_json::to_value(until("2026-12-02T11:00:00Z")).unwrap(),
        json!({"kind": "at", "at": "2026-12-02T11:00:00Z"})
    );
}

#[test]
fn a_stored_schedule_round_trips_and_an_unknown_field_is_refused() {
    // Arrange
    let schedule = five_minutely();
    let mut extra = stored(&schedule);
    extra["owner"] = json!("someone");

    // Act
    let round_trip = decode(stored(&schedule)).unwrap();
    let refused = decode(extra);

    // Assert
    assert_eq!(round_trip, schedule);
    assert!(refused.is_err());
}

#[test]
fn a_stored_schedule_whose_state_and_times_disagree_is_refused() {
    // Arrange: each change breaks one rule the machine keeps.
    let schedule = five_minutely();
    let breaks: [(&str, Value); 6] = [
        ("nextDueAt", Value::Null),
        ("nextDueAt", json!("2026-12-02T10:02:00Z")),
        ("state", json!("disabled")),
        ("anchorAt", json!("2026-12-02T10:05:00Z")),
        ("updatedAt", json!("2026-12-02T09:00:00Z")),
        (
            "endsAt",
            json!({"kind": "at", "at": "2026-12-02T09:55:00Z"}),
        ),
    ];

    for (field, value) in breaks {
        let mut broken = stored(&schedule);
        broken[field] = value.clone();

        // Act
        let decoded = decode(broken);

        // Assert
        assert!(decoded.is_err(), "{field} = {value} must be refused");
    }
}

#[test]
fn a_next_due_at_or_before_the_evaluated_time_is_refused() {
    // Arrange
    let mut evaluated = stored(&five_minutely());
    evaluated["evaluatedThroughAt"] = json!("2026-12-02T10:00:00Z");

    // Act
    let decoded = decode(evaluated);

    // Assert
    assert!(decoded.is_err());
}

#[test]
fn a_stored_next_due_time_the_timing_rule_never_produces_is_refused() {
    // Arrange: one schedule of each timing form, created at 10:00 with no end, and a next due
    // time on the grid and after the anchor that its rule does produce, and one it does not.
    let created = "2026-12-02T10:00:00Z";
    let cron = TimingRule::Cron {
        expression: "30 * * * *".to_owned(),
        timezone: "UTC".to_owned(),
    };
    let cases = [
        (
            TimingRule::At {
                at: at("2026-12-02T10:30:00Z"),
            },
            "2026-12-02T10:30:00Z",
            "2026-12-02T10:05:00Z",
        ),
        (
            TimingRule::After { seconds: 600 },
            "2026-12-02T10:10:00Z",
            "2026-12-02T10:15:00Z",
        ),
        (
            TimingRule::Interval { seconds: 900 },
            "2026-12-02T10:15:00Z",
            "2026-12-02T10:10:00Z",
        ),
        (cron, "2026-12-02T11:30:00Z", "2026-12-02T10:35:00Z"),
    ];

    for (timing, produced, never_produced) in cases {
        let schedule = crate::s4b_test_fixtures::admitted(timing, ScheduleEnd::None {}, created);
        let mut valid = stored(&schedule);
        valid["nextDueAt"] = json!(produced);
        let mut corrupt = stored(&schedule);
        corrupt["nextDueAt"] = json!(never_produced);

        // Act
        let accepted = decode(valid);
        let refused = decode(corrupt);

        // Assert
        assert!(
            accepted.is_ok(),
            "{:?} produces {produced}",
            schedule.timing
        );
        assert!(
            refused.is_err(),
            "{:?} never produces {never_produced}",
            schedule.timing
        );
    }
}

#[test]
fn a_cron_whose_first_occurrence_falls_on_its_anchor_is_admitted_and_decodes() {
    // Arrange: every five minutes, created at 10:02, so the anchor and the first run are both
    // 10:05.
    let every_five = TimingRule::Cron {
        expression: "*/5 * * * *".to_owned(),
        timezone: "UTC".to_owned(),
    };

    // Act
    let schedule = crate::s4b_test_fixtures::admitted(
        every_five,
        ScheduleEnd::None {},
        "2026-12-02T10:02:00Z",
    );
    let decoded = decode(stored(&schedule));

    // Assert
    assert_eq!(schedule.anchor_at, at("2026-12-02T10:05:00Z"));
    assert_eq!(schedule.next_due_at, Some(at("2026-12-02T10:05:00Z")));
    assert_eq!(decoded.unwrap(), schedule);
}

#[test]
fn a_run_timeout_is_one_second_to_seven_days_and_defaults_to_one_hour() {
    // Act
    let bounds = [0, 1, 604_800, 604_801].map(|seconds| RunTimeoutSeconds::try_from(seconds).ok());
    let decoded = serde_json::from_value::<RunTimeoutSeconds>(json!(0));

    // Assert
    assert_eq!(
        bounds.map(|timeout| timeout.map(RunTimeoutSeconds::seconds)),
        [None, Some(1), Some(604_800), None]
    );
    assert!(decoded.is_err());
    assert_eq!(RunTimeoutSeconds::default().seconds(), 3_600);
}

#[test]
fn a_refusal_reads_back_and_a_unit_refusal_takes_no_field() {
    // Arrange
    let owned = ScheduleRefusal::ThreadOwnedBySchedule {
        schedule_id: five_minutely().schedule_id,
    };

    // Act
    let round_trip: ScheduleRefusal =
        serde_json::from_value(serde_json::to_value(&owned).unwrap()).unwrap();
    let extra = serde_json::from_value::<ScheduleRefusal>(json!({
        "kind": "notAuthorized",
        "field": "x"
    }));

    // Assert
    assert_eq!(round_trip, owned);
    assert!(extra.is_err());
    assert_eq!(at("2026-12-02T10:00:00Z"), five_minutely().created_at);
}
