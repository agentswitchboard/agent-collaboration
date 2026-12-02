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
