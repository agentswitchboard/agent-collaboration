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

/// The run of the 10:00 mark, recorded at `recorded` and stored in `state`.
fn stored_late(recorded: &str, retry_count: u8, state: Value) -> Value {
    let mut run = stored(&run_of(&five_minutely(), ScheduleRunState::Due {}));
    run["createdAt"] = json!(recorded);
    run["updatedAt"] = json!("2026-12-02T18:00:00Z");
    run["retryCount"] = json!(retry_count);
    run["state"] = state;
    run
}

fn retrying(retries_used: u8, next_retry_at: &str) -> Value {
    json!({"kind": "retrying", "retriesUsed": retries_used, "nextRetryAt": next_retry_at,
           "lastReason": "macOffline"})
}

#[test]
fn a_run_recorded_late_keeps_its_retries_at_the_marks_after_it_was_recorded() {
    let recorded = "2026-12-02T14:02:00Z";
    for (retries, next, decodes) in [
        (1, "2026-12-02T14:05:00Z", true),
        (2, "2026-12-02T14:10:00Z", true),
        (3, "2026-12-02T14:15:00Z", true),
        (1, "2026-12-02T14:10:00Z", false),
        (3, "2026-12-02T14:20:00Z", false),
        (1, "2026-12-02T14:00:00Z", false),
        // Counted from the 10:00 mark, but before the run existed.
        (1, "2026-12-02T10:05:00Z", false),
    ] {
        // Act
        let decoded = serde_json::from_value::<ScheduleRunRecord>(stored_late(
            recorded,
            retries,
            retrying(retries, next),
        ));

        // Assert
        assert_eq!(decoded.is_ok(), decodes, "retry {retries} at {next}");
    }
}

#[test]
fn a_run_recorded_late_is_not_unconfirmed_before_its_own_fifteen_minutes_are_over() {
    for (expired, decodes) in [
        ("2026-12-02T14:15:50Z", false),
        ("2026-12-02T14:15:50.001Z", true),
    ] {
        // Act
        let decoded = serde_json::from_value::<ScheduleRunRecord>(stored_late(
            "2026-12-02T14:02:00Z",
            0,
            json!({"kind": "startUnconfirmed", "expiredAt": expired}),
        ));

        // Assert
        assert_eq!(decoded.is_ok(), decodes, "{expired}");
    }
}

#[test]
fn rows_an_earlier_release_stored_for_a_run_recorded_late_still_decode() {
    // Arrange: recorded seven minutes late, when the tries still counted from the 10:00 mark.
    let recorded = "2026-12-02T10:07:00Z";
    let rows = [
        (2, retrying(2, "2026-12-02T10:10:00Z")),
        (3, retrying(3, "2026-12-02T10:15:00Z")),
        (
            0,
            json!({"kind": "startUnconfirmed", "expiredAt": "2026-12-02T10:15:50.001Z"}),
        ),
        (
            0,
            json!({"kind": "missed", "missedAt": "2026-12-02T10:16:00Z",
                   "reason": "retryWindowExpired"}),
        ),
    ];

    for (retries, state) in rows {
        // Act
        let decoded = serde_json::from_value::<ScheduleRunRecord>(stored_late(
            recorded,
            retries,
            state.clone(),
        ));

        // Assert
        assert!(decoded.is_ok(), "{state}: {decoded:?}");
    }
}
