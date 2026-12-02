//! Admission keeps every time on the five-minute grid and inside the schedule's end, an own
//! thread belongs to one schedule whatever its state, only the creator, the target session or
//! the owner may change a schedule, and the 60-day cleanup never takes live work.
use super::*;
use crate::s4b_run_model::{MissedReason, ScheduleRunState, StartAttempt, StartFailureReason};
use crate::s4b_schedule_model::ScheduleRefusal as Refusal;
use crate::s4b_test_fixtures::{
    SequenceIds, VersionFourIds, admitted, as_session, at, context, definition, every,
    five_minutely, owner, person, run_of, session, target, until,
};
use hegel::generators as gs;

const CREATED: &str = "2026-12-02T10:02:00Z";

fn admit(
    ownership: ThreadOwnership,
    timing: TimingRule,
    ends_at: ScheduleEnd,
    existing: &[ScheduleRecord],
) -> Result<ScheduleRecord, ScheduleRefusal> {
    admit_schedule(
        definition(as_session("creator"), ownership, timing, ends_at),
        existing,
        &mut context(at(CREATED), &mut SequenceIds(0x200)),
    )
}

fn timing_refusal(timing: TimingRule, ends_at: ScheduleEnd) -> Option<ScheduleRefusal> {
    admit(ThreadOwnership::ExistingSession, timing, ends_at, &[]).err()
}

fn grid(field: &str) -> ScheduleRefusal {
    Refusal::timing(field, TimingRequirement::FiveMinuteGrid)
}

fn cron(expression: &str, timezone: &str) -> TimingRule {
    TimingRule::Cron {
        expression: expression.to_owned(),
        timezone: timezone.to_owned(),
    }
}

#[test]
fn off_grid_or_past_timing_is_refused_never_rounded() {
    // Arrange
    let none = ScheduleEnd::None {};
    let cases = [
        (
            TimingRule::At {
                at: at("2026-12-02T10:07:00Z"),
            },
            grid("timing.at"),
        ),
        (
            TimingRule::At {
                at: at("2026-12-02T10:00:00Z"),
            },
            Refusal::timing("timing.at", TimingRequirement::FutureTime),
        ),
        (TimingRule::After { seconds: 301 }, grid("timing.seconds")),
        (every(0), grid("timing.seconds")),
        (every(120), grid("timing.seconds")),
        (cron("7 * * * *", "UTC"), grid("timing.expression")),
        (
            cron("0 * * *", "UTC"),
            Refusal::invalid("timing.expression"),
        ),
        (
            cron("0 * * * *", "Mars/Olympus"),
            Refusal::invalid("timing.timezone"),
        ),
        (every(31_536_300), Refusal::invalid("timing.seconds")),
    ];

    for (timing, refusal) in cases {
        // Act
        let refused = timing_refusal(timing.clone(), none);

        // Assert
        assert_eq!(refused, Some(refusal), "{timing:?}");
    }
}

#[test]
fn an_end_off_the_grid_before_creation_or_before_the_first_occurrence_is_refused() {
    // Act
    let refusals = [
        until("2026-12-02T12:01:00Z"),
        until("2026-12-02T10:00:00Z"),
        until("2026-12-02T10:05:00Z"),
    ]
    .map(|end| timing_refusal(TimingRule::After { seconds: 600 }, end));

    // Assert
    assert_eq!(
        refusals,
        [
            Some(grid("endsAt")),
            Some(Refusal::invalid("endsAt")),
            Some(Refusal::NoOccurrence {}),
        ]
    );
}

#[test]
fn a_schedule_lives_past_seven_days_and_its_first_occurrence_is_on_the_grid() {
    // Act
    let monthly = admit(
        ThreadOwnership::ExistingSession,
        every(2_592_000),
        ScheduleEnd::None {},
        &[],
    )
    .unwrap();
    let nightly = admit(
        ThreadOwnership::ExistingSession,
        cron("30 2 * * *", "America/New_York"),
        until("2027-06-01T00:00:00Z"),
        &[],
    )
    .unwrap();

    // Assert: anchored on the first mark after creation; nothing caps the lifetime.
    assert_eq!(monthly.anchor_at, at("2026-12-02T10:05:00Z"));
    assert_eq!(monthly.next_due_at, Some(at("2026-12-02T10:05:00Z")));
    assert_eq!(monthly.state, ScheduleLifecycleState::Active);
    assert_eq!(nightly.next_due_at, Some(at("2026-12-03T07:30:00Z")));
    assert_eq!(
        uuid::Uuid::parse_str(monthly.schedule_id.as_str())
            .unwrap()
            .get_version_num(),
        7
    );
}

#[test]
fn an_identifier_that_is_not_uuid_v7_is_refused() {
    // Act
    let refused = admit_schedule(
        definition(
            as_session("creator"),
            ThreadOwnership::ExistingSession,
            every(300),
            ScheduleEnd::None {},
        ),
        [],
        &mut context(at(CREATED), &mut VersionFourIds),
    );

    // Assert
    assert_eq!(refused, Err(Refusal::InvalidIdentifier {}));
}

fn on_target(ownership: ThreadOwnership, state: ScheduleLifecycleState) -> ScheduleRecord {
    let mut schedule = admit(ownership, every(300), ScheduleEnd::None {}, &[]).unwrap();
    schedule.state = state;
    if state != ScheduleLifecycleState::Active {
        schedule.next_due_at = None;
    }
    schedule
}

#[test]
fn an_own_thread_is_held_in_every_state_and_names_its_schedule() {
    for state in [
        ScheduleLifecycleState::Active,
        ScheduleLifecycleState::Disabled,
        ScheduleLifecycleState::Finished,
    ] {
        // Arrange
        let owning = on_target(ThreadOwnership::OwnThread, state);
        let owned = Refusal::ThreadOwnedBySchedule {
            schedule_id: owning.schedule_id.clone(),
        };

        // Act
        let both = [ThreadOwnership::ExistingSession, ThreadOwnership::OwnThread]
            .map(|ownership| check_thread_ownership(&target(), ownership, [&owning]));
        let elsewhere =
            check_thread_ownership(&session("elsewhere"), ThreadOwnership::OwnThread, [&owning]);

        // Assert
        assert_eq!(both, [Err(owned.clone()), Err(owned)], "{state:?}");
        assert_eq!(elsewhere, Ok(()));
    }
}

#[test]
fn an_ordinary_session_takes_many_schedules_but_no_own_thread_schedule() {
    // Arrange
    let first = on_target(
        ThreadOwnership::ExistingSession,
        ScheduleLifecycleState::Disabled,
    );
    let second = on_target(
        ThreadOwnership::ExistingSession,
        ScheduleLifecycleState::Active,
    );

    // Act
    let another = check_thread_ownership(
        &target(),
        ThreadOwnership::ExistingSession,
        [&first, &second],
    );
    let own = check_thread_ownership(&target(), ThreadOwnership::OwnThread, [&first, &second]);

    // Assert
    assert_eq!(another, Ok(()));
    assert_eq!(
        own,
        Err(Refusal::ThreadHasSchedule {
            schedule_id: first.schedule_id
        })
    );
}

#[hegel::test]
fn admissions_never_leave_an_own_thread_shared(case: hegel::TestCase) {
    let sessions = ["alpha", "bravo"];
    let mut stored: Vec<ScheduleRecord> = Vec::new();
    for step in 0..case.draw(gs::integers::<u64>().min_value(1).max_value(20)) {
        let target = session(sessions[usize::from(case.draw(gs::booleans()))]);
        let ownership = if case.draw(gs::booleans()) {
            ThreadOwnership::OwnThread
        } else {
            ThreadOwnership::ExistingSession
        };
        let mut asked = definition(owner(), ownership, every(300), ScheduleEnd::None {});
        asked.target = target.clone();
        let admitted = admit_schedule(
            asked,
            &stored,
            &mut context(at(CREATED), &mut SequenceIds(0x1000 + step * 4)),
        );
        let owned_before = stored.iter().any(|schedule| {
            schedule.target == target && schedule.ownership == ThreadOwnership::OwnThread
        });
        let used_before = stored.iter().any(|schedule| schedule.target == target);
        match admitted {
            Ok(schedule) => {
                assert!(!owned_before, "an own thread never takes a second schedule");
                assert!(
                    ownership == ThreadOwnership::ExistingSession || !used_before,
                    "an own-thread schedule starts on an unused session"
                );
                stored.push(schedule);
            }
            Err(Refusal::ThreadOwnedBySchedule { .. }) => assert!(owned_before),
            Err(Refusal::ThreadHasSchedule { .. }) => {
                assert!(ownership == ThreadOwnership::OwnThread && used_before);
            }
            Err(other) => panic!("unexpected refusal {other:?}"),
        }
        for name in sessions {
            let on_session: Vec<_> = stored
                .iter()
                .filter(|schedule| schedule.target == session(name))
                .collect();
            let owners = on_session
                .iter()
                .filter(|schedule| schedule.ownership == ThreadOwnership::OwnThread)
                .count();
            assert!(
                owners == 0 || on_session.len() == 1,
                "an own thread is exclusive"
            );
        }
    }
}

#[test]
fn only_the_creator_the_target_session_or_the_owner_may_change_a_schedule() {
    // Arrange: a session-made schedule and a person-made one.
    let by_session = five_minutely();
    let mut by_person = five_minutely();
    by_person.creator = person(0xc1).as_creator();

    // Act
    let session_made = [
        as_session("creator"),
        as_session("target"),
        owner(),
        as_session("other"),
        person(0xc1),
    ]
    .map(|actor| can_mutate_schedule(&actor, &by_session).is_ok());
    let person_made = [
        person(0xc1),
        person(0xc2),
        as_session("target"),
        as_session("creator"),
    ]
    .map(|actor| can_mutate_schedule(&actor, &by_person).is_ok());

    // Assert
    assert_eq!(session_made, [true, true, true, false, false]);
    assert_eq!(person_made, [true, false, true, false]);
    assert_eq!(
        can_mutate_schedule(&as_session("other"), &by_session),
        Err(Refusal::NotAuthorized {})
    );
}

#[test]
fn a_run_is_removed_sixty_days_after_it_ended_and_live_runs_never() {
    // Arrange
    let schedule = five_minutely();
    let ended = at("2026-12-02T10:30:00Z");
    let sixty_days = at("2027-01-31T10:30:00Z");
    let a_millisecond_early = sixty_days - chrono::Duration::milliseconds(1);
    let live = [
        ScheduleRunState::Due {},
        ScheduleRunState::Starting {
            attempt: StartAttempt::AT_MARK,
        },
        ScheduleRunState::Running {
            started_at: at("2026-12-02T10:00:00Z"),
            timeout_at: at("2026-12-02T11:00:00Z"),
        },
    ];
    let finished = [
        ScheduleRunState::Finished {
            started_at: at("2026-12-02T10:00:00Z"),
            finished_at: ended,
        },
        ScheduleRunState::Missed {
            missed_at: ended,
            reason: MissedReason::from(StartFailureReason::SessionGone),
        },
    ];

    // Act
    let live_eligible = live.map(|state| {
        is_run_retention_eligible(&run_of(&schedule, state), at("2030-01-01T00:00:00Z"))
    });
    let ended_eligible = finished.map(|state| {
        let run = run_of(&schedule, state);
        (
            is_run_retention_eligible(&run, a_millisecond_early),
            is_run_retention_eligible(&run, sixty_days),
        )
    });

    // Assert
    assert_eq!(live_eligible, [false, false, false]);
    assert_eq!(ended_eligible, [(false, true), (false, true)]);
}

#[test]
fn only_a_schedule_finished_sixty_days_ago_is_removed() {
    // Arrange
    let later = at("2030-01-01T00:00:00Z");
    let mut finished = five_minutely();
    finished.state = ScheduleLifecycleState::Finished;
    finished.next_due_at = None;
    let mut disabled = finished.clone();
    disabled.state = ScheduleLifecycleState::Disabled;
    let finished_at = finished.updated_at;

    // Act
    let eligible = [
        is_schedule_retention_eligible(&five_minutely(), later),
        is_schedule_retention_eligible(&disabled, later),
        is_schedule_retention_eligible(&finished, finished_at + chrono::Duration::days(59)),
        is_schedule_retention_eligible(&finished, finished_at + chrono::Duration::days(60)),
    ];

    // Assert
    assert_eq!(eligible, [false, false, false, true]);
    assert_eq!(
        admitted(every(300), ScheduleEnd::None {}, CREATED).target,
        target()
    );
}
