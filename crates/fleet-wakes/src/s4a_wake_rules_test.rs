//! Every R2 (timing), R3 (limits) and R4 / CO1 (one wake per session) case row.
use super::*;
use crate::s4a_test_fixtures::{
    SequenceIds, VersionFourIds, admitted, as_session, at, context, every, owner, repeating,
    request, session, target, until,
};
use crate::s4a_wake_model::WakeCaller;
use workspace_model::automation_timing::{FinishReason, WakeState};

const CREATED: &str = "2026-12-02T10:02:00Z";

fn timing_at(text: &str) -> TimingRule {
    TimingRule::At { at: at(text) }
}

fn cron(expression: &str, timezone: &str) -> TimingRule {
    TimingRule::Cron {
        expression: expression.to_owned(),
        timezone: timezone.to_owned(),
    }
}

fn admit(timing: TimingRule, expiry: ExpiryRule) -> Result<(EngineTime, EngineTime), WakeRefusal> {
    admit_timing(&timing, &expiry, at(CREATED))
}

fn violation(
    field: &str,
    requirement: TimingRequirement,
) -> Result<(EngineTime, EngineTime), WakeRefusal> {
    Err(WakeRefusal::timing(field, requirement))
}

/// The occurrences of an admitted wake, in order, from its first until its end.
fn occurrences(wake: &AdmittedWake) -> Vec<EngineTime> {
    let mut found = vec![wake.first_due_at];
    while let Some(next) = occurrence_after(wake, *found.last().unwrap()).unwrap() {
        found.push(next);
    }
    found
}

#[test]
fn r2_an_instant_on_a_mark_is_accepted_and_off_the_grid_is_refused_naming_the_field() {
    assert_eq!(
        admit(timing_at("2026-12-02T10:05:00Z"), ExpiryRule::None),
        Ok((at("2026-12-02T10:05:00Z"), at("2026-12-03T10:05:00Z")))
    );
    assert_eq!(
        admit(timing_at("2026-12-02T10:07:00Z"), ExpiryRule::None),
        violation("timing.at", TimingRequirement::FiveMinuteGrid)
    );
    assert_eq!(
        admit(timing_at("2026-12-02T10:05:00.5Z"), ExpiryRule::None),
        violation("timing.at", TimingRequirement::FiveMinuteGrid)
    );
}

#[test]
fn r2_relative_timing_counts_from_creation_and_moves_up_to_the_next_mark() {
    let interval = admitted(
        "creator",
        every(300),
        until("2026-12-02T10:31:00Z"),
        CREATED,
    );
    assert_eq!(
        occurrences(&interval.definition),
        ["10:10", "10:15", "10:20", "10:25", "10:30"]
            .map(|minute| at(&format!("2026-12-02T{minute}:00Z")))
    );
    let after = |created: &str| {
        admit_timing(
            &TimingRule::After { seconds: 600 },
            &ExpiryRule::None,
            at(created),
        )
        .map(|(due, _)| due)
    };
    assert_eq!(
        after("2026-12-02T10:02:00Z"),
        Ok(at("2026-12-02T10:15:00Z"))
    );
    assert_eq!(
        after("2026-12-02T10:05:00Z"),
        Ok(at("2026-12-02T10:15:00Z"))
    );
}

#[test]
fn r2_an_interval_steps_from_its_first_mark_and_is_never_clock_aligned_cron() {
    let hourly = admitted(
        "creator",
        every(3_600),
        until("2026-12-02T13:10:00Z"),
        CREATED,
    );
    assert_eq!(
        occurrences(&hourly.definition),
        ["11:05", "12:05", "13:05"].map(|minute| at(&format!("2026-12-02T{minute}:00Z")))
    );
}

#[test]
fn r2_d7_an_instant_at_or_before_now_is_refused_as_future_time() {
    for past in ["2026-12-02T09:55:00Z", "2026-12-02T10:00:00Z"] {
        assert_eq!(
            admit(timing_at(past), ExpiryRule::None),
            violation("timing.at", TimingRequirement::FutureTime)
        );
    }
    assert_eq!(
        admit_timing(
            &timing_at("2026-12-02T10:05:00Z"),
            &ExpiryRule::None,
            at("2026-12-02T10:05:00Z")
        ),
        violation("timing.at", TimingRequirement::FutureTime)
    );
}

#[test]
fn r2_r3_a_one_shot_may_be_due_exactly_seven_days_ahead_and_no_later() {
    let created = "2026-12-02T10:05:00Z";
    let admit_at = |due: &str| admit_timing(&timing_at(due), &ExpiryRule::None, at(created));
    assert!(admit_at("2026-12-09T10:05:00Z").is_ok());
    assert!(admit_at("2026-12-08T10:05:00Z").is_ok(), "six days ahead");
    assert_eq!(
        admit_at("2026-12-09T10:10:00Z"),
        violation("timing.at", TimingRequirement::WithinSevenDays)
    );
    assert_eq!(
        admit_at("2026-12-10T10:05:00Z"),
        violation("timing.at", TimingRequirement::WithinSevenDays),
        "eight days ahead"
    );
    assert_eq!(
        admit_at("2026-12-09T10:06:00Z"),
        violation("timing.at", TimingRequirement::FiveMinuteGrid),
        "one minute past seven days is also off the grid"
    );
    let after = |seconds| {
        admit_timing(
            &TimingRule::After { seconds },
            &ExpiryRule::None,
            at(created),
        )
    };
    assert!(after(604_800).is_ok());
    assert_eq!(
        after(604_800 + 300),
        violation("timing.seconds", TimingRequirement::WithinSevenDays)
    );
    // Moving up to the next mark never stretches past seven days.
    assert_eq!(
        admit(TimingRule::After { seconds: 604_800 }, ExpiryRule::None),
        violation("timing.seconds", TimingRequirement::WithinSevenDays)
    );
}

#[test]
fn r2_durations_are_whole_five_minute_steps_of_at_least_one() {
    for seconds in [0, 299, 420, 301] {
        for timing in [TimingRule::After { seconds }, every(seconds)] {
            assert_eq!(
                admit(timing, until("2026-12-03T10:00:00Z")),
                violation("timing.seconds", TimingRequirement::FiveMinuteGrid),
                "{seconds} seconds"
            );
        }
    }
}

#[test]
fn r2_a_valid_cron_the_calendar_never_satisfies_has_no_occurrence() {
    // 30 February never comes; schedules answer the same expression with no occurrence.
    for timezone in ["UTC", "America/New_York"] {
        assert_eq!(
            admit(cron("0 9 30 2 *", timezone), until("2026-12-03T10:00:00Z")),
            Err(WakeRefusal::NoOccurrence),
            "{timezone}"
        );
    }
}

#[test]
fn r2_cron_needs_a_valid_expression_an_explicit_timezone_and_marks_only() {
    let expiry = || until("2026-12-03T10:00:00Z");
    let invalid = |field: &str| Err(WakeRefusal::invalid(field));
    assert_eq!(
        admit(cron("0 9 * * *", ""), expiry()),
        invalid("timing.timezone")
    );
    assert_eq!(
        admit(cron("0 9 * * *", "Mars/Olympus"), expiry()),
        invalid("timing.timezone")
    );
    assert_eq!(
        admit(cron("0 9 * * *", "utc"), expiry()),
        invalid("timing.timezone")
    );
    assert_eq!(
        admit(cron("0 9 * *", "UTC"), expiry()),
        invalid("timing.expression")
    );
    assert_eq!(
        admit(cron("61 9 * * *", "UTC"), expiry()),
        invalid("timing.expression")
    );
    for off_grid in ["*/7 * * * *", "3 * * * *", "* * * * *"] {
        assert_eq!(
            admit(cron(off_grid, "UTC"), expiry()),
            violation("timing.expression", TimingRequirement::FiveMinuteGrid),
            "{off_grid}"
        );
    }
    assert_eq!(
        admit(cron("*/15 * * * *", "Asia/Kathmandu"), expiry()),
        Ok((at("2026-12-02T10:15:00Z"), at("2026-12-03T10:00:00Z")))
    );
}

#[test]
fn r2_cron_follows_new_york_wall_time_across_spring_forward_and_fall_back() {
    let wake = |created: &str, end: &str| {
        admitted(
            "creator",
            cron("0 9 * * *", "America/New_York"),
            until(end),
            created,
        )
    };
    let spring = wake("2026-03-06T12:00:00Z", "2026-03-10T00:00:00Z");
    assert_eq!(
        occurrences(&spring.definition),
        [
            "2026-03-06T14:00:00Z",
            "2026-03-07T14:00:00Z",
            "2026-03-08T13:00:00Z",
            "2026-03-09T13:00:00Z",
        ]
        .map(at)
    );
    let fall = wake("2026-10-30T12:00:00Z", "2026-11-03T00:00:00Z");
    assert_eq!(
        occurrences(&fall.definition),
        [
            "2026-10-30T13:00:00Z",
            "2026-10-31T13:00:00Z",
            "2026-11-01T14:00:00Z",
            "2026-11-02T14:00:00Z",
        ]
        .map(at)
    );
}

#[test]
fn r3_one_shot_end_defaults_to_and_is_bounded_by_a_day_after_due() {
    let due = || timing_at("2026-12-02T10:05:00Z");
    assert_eq!(
        admit(due(), until("2026-12-02T11:00:00Z")),
        Ok((at("2026-12-02T10:05:00Z"), at("2026-12-02T11:00:00Z")))
    );
    assert!(admit(due(), until("2026-12-03T10:05:00Z")).is_ok());
    assert_eq!(
        admit(due(), until("2026-12-03T10:05:01Z")),
        Err(WakeRefusal::LifetimeTooLong {
            max_seconds: 86_400
        })
    );
    for not_after_due in ["2026-12-02T10:05:00Z", "2026-12-02T10:03:00Z"] {
        assert_eq!(
            admit(due(), until(not_after_due)),
            Err(WakeRefusal::invalid("expiry.at"))
        );
    }
    assert_eq!(
        admit(due(), ExpiryRule::After { seconds: 0 }),
        Err(WakeRefusal::invalid("expiry.seconds"))
    );
}

#[test]
fn r3_a_repeating_wake_must_end_within_seven_days_of_creation() {
    assert_eq!(
        admit(every(300), ExpiryRule::None),
        Err(WakeRefusal::ExpiryRequired)
    );
    assert_eq!(
        admit(cron("0 * * * *", "UTC"), ExpiryRule::None),
        Err(WakeRefusal::ExpiryRequired)
    );
    assert_eq!(
        admit(every(300), until("2026-12-11T10:02:00Z")),
        Err(WakeRefusal::LifetimeTooLong {
            max_seconds: 604_800
        }),
        "nine days out"
    );
    assert!(admit(every(300), until("2026-12-09T10:02:00Z")).is_ok());
    assert!(admit(every(300), ExpiryRule::After { seconds: 604_800 }).is_ok());
    assert_eq!(
        admit(every(300), ExpiryRule::After { seconds: 604_801 }),
        Err(WakeRefusal::LifetimeTooLong {
            max_seconds: 604_800
        })
    );
    assert_eq!(
        admit(every(300), until("2026-12-02T10:02:00Z")),
        Err(WakeRefusal::invalid("expiry.at"))
    );
    assert_eq!(
        admit(every(3_600), until("2026-12-02T10:30:00Z")),
        Err(WakeRefusal::NoOccurrence)
    );
}

#[test]
fn r3_the_end_is_exclusive() {
    let wake = repeating("creator");
    assert_eq!(
        occurrences(&wake.definition),
        ["10:05", "10:10", "10:15", "10:20", "10:25"]
            .map(|minute| at(&format!("2026-12-02T{minute}:00Z")))
    );
    assert_eq!(
        occurrence_at_or_after(&wake.definition, at("2026-12-02T10:30:00Z")).unwrap(),
        None
    );
    assert_eq!(
        admit(every(300), until("2026-12-02T10:10:00Z")).map(|(first, _)| first),
        Err(WakeRefusal::NoOccurrence),
        "the only mark is the end itself"
    );
}

fn holder() -> WakeSlotHolder {
    WakeSlotHolder::of(&repeating("creator")).unwrap()
}

fn second_wake(
    caller: WakeCaller,
    on_existing: OnExistingWake,
) -> Result<WakeAdmission, WakeRefusal> {
    let mut second = request(caller, every(600), until("2026-12-02T12:00:00Z"));
    second.on_existing = on_existing;
    admit_wake(
        second,
        Some(&holder()),
        &mut context(at(CREATED), &mut SequenceIds(0x200)),
    )
}

#[test]
fn r4_co1_a_second_wake_is_refused_naming_the_existing_wake_and_its_creator() {
    let exists = Err(WakeRefusal::WakeExists {
        existing_wake_id: holder().wake_id,
        creator: holder().creator,
    });
    for caller in [
        as_session("creator"),
        as_session("target"),
        owner(),
        as_session("other"),
    ] {
        assert_eq!(second_wake(caller, OnExistingWake::Refuse), exists);
    }
    assert_eq!(
        second_wake(as_session("other"), OnExistingWake::Replace),
        exists
    );
}

#[test]
fn r4_co1_the_creator_the_target_or_the_owner_may_replace() {
    for caller in [as_session("creator"), as_session("target"), owner()] {
        let admission = second_wake(caller.clone(), OnExistingWake::Replace).unwrap();
        assert_eq!(admission.replaces, Some(holder().wake_id));
        assert_eq!(admission.wake.state, WakeState::Active);
        assert_eq!(admission.wake.definition.creator, caller.as_creator());
        assert_ne!(admission.wake.definition.wake_id, holder().wake_id);
    }
}

#[test]
fn r4_only_active_and_paused_wakes_hold_the_slot() {
    let mut wake = repeating("creator");
    for (state, holds) in [
        (WakeState::Active, true),
        (WakeState::Paused, true),
        (WakeState::Cancelled, false),
        (
            WakeState::Finished {
                reason: FinishReason::Completed,
            },
            false,
        ),
        (
            WakeState::Finished {
                reason: FinishReason::TimeLimit,
            },
            false,
        ),
    ] {
        wake.state = state;
        assert_eq!(WakeSlotHolder::of(&wake).is_some(), holds, "{state:?}");
    }
    assert_eq!(holder().target, target());
    assert_ne!(holder().target, session("creator"));
}

#[test]
fn admission_records_the_creator_and_mints_only_uuidv7_identities() {
    let admission = admit_wake(
        request(
            as_session("creator"),
            every(300),
            until("2026-12-02T11:00:00Z"),
        ),
        None,
        &mut context(at(CREATED), &mut SequenceIds(0x300)),
    )
    .unwrap();
    assert_eq!(admission.replaces, None);
    assert_eq!(admission.wake.definition.created_at, at(CREATED));
    assert_eq!(admission.wake.next_due_at, Some(at("2026-12-02T10:10:00Z")));
    assert_eq!(
        admission.wake.definition.wake_id.as_str(),
        "01890f2e-7b4c-7cc0-98c4-000000000301"
    );
    assert_eq!(
        admit_wake(
            request(
                as_session("creator"),
                every(300),
                until("2026-12-02T11:00:00Z")
            ),
            None,
            &mut context(at(CREATED), &mut VersionFourIds),
        ),
        Err(WakeRefusal::InvalidIdentifier)
    );
}

#[test]
fn a_zero_or_off_grid_interval_is_a_typed_error_never_a_division_by_zero() {
    // Arrange: an admitted wake whose step has been damaged.
    let admitted = repeating("creator").definition;
    let later = admitted.first_due_at + chrono::Duration::minutes(7);
    for seconds in [0, 301] {
        let damaged = AdmittedWake {
            timing: TimingRule::Interval { seconds },
            ..admitted.clone()
        };

        // Act
        let next = occurrence_at_or_after(&damaged, later);
        let holds = admitted_timing_holds(
            &damaged.timing,
            damaged.created_at,
            damaged.first_due_at,
            damaged.expires_at,
        );

        // Assert
        assert!(
            matches!(next, Err(TimingError::InvalidDuration)),
            "{seconds}: {next:?}"
        );
        assert!(!holds, "{seconds}");
    }
    assert!(admitted_timing_holds(
        &admitted.timing,
        admitted.created_at,
        admitted.first_due_at,
        admitted.expires_at,
    ));
}
