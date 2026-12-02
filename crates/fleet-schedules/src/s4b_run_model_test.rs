//! A run row decodes only in its exact shape: a UUIDv7 run id, at most three retries, a
//! failure summary refused rather than cut, and a state whose times and retries agree.
use super::*;
use crate::s4b_test_fixtures::{at, five_minutely, run_of};
use serde_json::{Value, json};

#[test]
fn a_run_id_is_a_canonical_uuid_v7() {
    // Act
    let ids = [
        "01890f2e-7b4c-7cc0-98c4-000000000001",
        "01890f2e-7b4c-4cc0-98c4-000000000001",
        "01890F2E-7B4C-7CC0-98C4-000000000001",
        "not an id",
    ]
    .map(|text| ScheduleRunId::try_from(text.to_owned()).is_ok());

    // Assert
    assert_eq!(ids, [true, false, false, false]);
}

#[test]
fn a_start_attempt_counts_the_mark_and_three_retries() {
    // Act
    let parsed = [0_u8, 3, 4].map(|value| StartAttempt::try_from(value).ok());
    let mut chain = vec![StartAttempt::AT_MARK];
    while let Some(next) = chain.last().and_then(|attempt| attempt.next()) {
        chain.push(next);
    }

    // Assert
    assert_eq!(
        parsed,
        [Some(StartAttempt::AT_MARK), Some(StartAttempt::LAST), None]
    );
    assert_eq!(
        chain
            .iter()
            .map(|attempt| attempt.get())
            .collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
}

#[test]
fn a_failure_summary_too_long_or_with_controls_is_refused_never_cut() {
    // Act
    let summaries = [
        String::new(),
        "x".repeat(RunFailureSummary::MAX_BYTES),
        "x".repeat(RunFailureSummary::MAX_BYTES + 1),
        "line one\nline\ttwo".to_owned(),
        "bell\u{7}".to_owned(),
    ]
    .map(|text| RunFailureSummary::try_from(text).map(|summary| summary.as_str().len()));

    // Assert
    assert_eq!(
        summaries.map(|summary| summary.ok()),
        [
            None,
            Some(RunFailureSummary::MAX_BYTES),
            None,
            Some(17),
            None
        ]
    );
}

fn stored(run: &ScheduleRunRecord) -> Value {
    serde_json::to_value(run).unwrap()
}

#[test]
fn a_stored_run_round_trips_and_a_unit_state_takes_no_field() {
    // Arrange
    let run = run_of(&five_minutely(), ScheduleRunState::Due {});
    let mut extra_state = stored(&run);
    extra_state["state"] = json!({"kind": "due", "attempt": 0});
    let mut extra_field = stored(&run);
    extra_field["forceStop"] = json!(true);

    // Act
    let round_trip: ScheduleRunRecord = serde_json::from_value(stored(&run)).unwrap();

    // Assert
    assert_eq!(round_trip, run);
    assert!(serde_json::from_value::<ScheduleRunRecord>(extra_state).is_err());
    assert!(serde_json::from_value::<ScheduleRunRecord>(extra_field).is_err());
}

#[test]
fn a_stored_run_whose_retries_or_times_disagree_is_refused() {
    // Arrange: each change breaks one rule the run machine keeps.
    let schedule = five_minutely();
    let due = at("2026-12-02T10:00:00Z");
    let running = run_of(
        &schedule,
        ScheduleRunState::Running {
            started_at: due,
            timeout_at: at("2026-12-02T11:00:00Z"),
        },
    );
    let breaks: [(&str, Value); 6] = [
        ("retryCount", json!(4)),
        ("retryCount", json!(1)),
        (
            "state",
            json!({"kind": "running", "startedAt": "2026-12-02T10:00:00Z",
                   "timeoutAt": "2026-12-02T10:30:00Z"}),
        ),
        (
            "state",
            json!({"kind": "retrying", "retriesUsed": 0, "nextRetryAt": "2026-12-02T10:05:00Z",
                   "lastReason": "macOffline"}),
        ),
        ("dueAt", json!("2026-12-02T10:01:00Z")),
        ("updatedAt", json!("2026-12-02T09:00:00Z")),
    ];
    assert!(serde_json::from_value::<ScheduleRunRecord>(stored(&running)).is_ok());

    for (field, value) in breaks {
        let mut broken = stored(&run_of(&schedule, ScheduleRunState::Due {}));
        if field == "state" {
            broken = stored(&running);
        }
        broken[field] = value.clone();

        // Act
        let decoded = serde_json::from_value::<ScheduleRunRecord>(broken);

        // Assert
        assert!(decoded.is_err(), "{field} = {value} must be refused");
    }
}

#[test]
fn every_start_failure_is_also_a_missed_reason() {
    // Act
    let missed = [
        StartFailureReason::MacOffline,
        StartFailureReason::SessionBusy,
        StartFailureReason::SessionBlocked,
        StartFailureReason::SessionGone,
    ]
    .map(MissedReason::from);

    // Assert
    assert_eq!(
        missed,
        [
            MissedReason::MacOffline,
            MissedReason::SessionBusy,
            MissedReason::SessionBlocked,
            MissedReason::SessionGone
        ]
    );
}
