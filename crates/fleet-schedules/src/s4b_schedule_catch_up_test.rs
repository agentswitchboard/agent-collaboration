#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Owner, 7 September: "After machine downtime, catch up once for missed times, then resume
//! ordinary scheduling." A mark Central reaches late still gets its run, and that run gets the
//! fifteen minutes of tries every run gets, counted from when Central came back.

use super::*;
use crate::{
    MissedReason, RunStart, ScheduleRunRecord, ScheduleRunState, StartAttempt, StartFailureReason,
    s4b_run_model::STARTING_RECOVERY_TIMEOUT,
};
use chrono::TimeDelta;

const HOUR: u32 = 3_600;
const DAY: u32 = 86_400;

/// How long after its mark Central reaches a schedule: a short outage and most of a workday.
const LATENESS: [TimeDelta; 2] = [TimeDelta::minutes(27), TimeDelta::minutes(4 * 60 + 2)];

/// A schedule every `seconds`, its first mark, and the store it lives in.
struct CentralAway {
    connection: SqliteConnection,
    schedule: AutomationId,
    due: EngineTime,
    ids: SequenceIds,
}

impl CentralAway {
    async fn every(seconds: u32) -> Self {
        Self::with_store(store().await, seconds).await
    }

    async fn with_store(mut connection: SqliteConnection, seconds: u32) -> Self {
        let mut ids = SequenceIds(0);
        let mut command = create(
            &session("target"),
            "existingSession",
            json!({"kind":"none"}),
            1,
        );
        let fields = command.as_object_mut().unwrap();
        fields.insert(
            "timing".into(),
            json!({"kind": "interval", "seconds": seconds}),
        );
        fields.insert("runTimeoutSeconds".into(), json!(900));
        let created = created(execute(&mut connection, &owner(), command, &mut ids, mark(0)).await);
        Self {
            connection,
            due: created.next_due_at().unwrap(),
            schedule: created.schedule_id().clone(),
            ids,
        }
    }

    /// Central reaches the schedule's `occurrence` at `now`.
    async fn fire(
        &mut self,
        occurrence: EngineTime,
        now: EngineTime,
        mac: bool,
    ) -> Option<RunStart> {
        let ScheduleDueResult::Applied {
            recorded_run: true,
            start,
            ..
        } = ScheduleService::new(&mut Lent(&mut self.connection))
            .fire_schedule(
                &self.schedule,
                occurrence,
                &|_| mac,
                &mut Context {
                    now,
                    ids: &mut self.ids,
                },
            )
            .await
            .unwrap()
        else {
            panic!("the mark must record a run")
        };
        start
    }

    /// Central reaches the run at the time its own store lists it as due.
    async fn progress(&mut self, run: &ScheduleRunRecord, mac: bool) -> Option<RunStart> {
        let now = self.listed_due(run).await;
        self.progress_at(run, now, mac).await
    }

    async fn progress_at(
        &mut self,
        run: &ScheduleRunRecord,
        now: EngineTime,
        mac: bool,
    ) -> Option<RunStart> {
        let result = ScheduleService::new(&mut Lent(&mut self.connection))
            .progress_run(
                &run.run_id,
                now,
                &|_| mac,
                &mut Context {
                    now,
                    ids: &mut self.ids,
                },
            )
            .await
            .unwrap();
        let ScheduleDueResult::Applied { start, .. } = result else {
            panic!("the store lists the run as due at {now}, and the run refuses it as stale")
        };
        start
    }

    /// The due time the store computes for a run, which the alarm hands back.
    async fn listed_due(&mut self, run: &ScheduleRunRecord) -> EngineTime {
        let millis: i64 = sqlx::query_scalar(
            "SELECT occurrence_ms FROM s4b_owner_due_times
             WHERE work_kind = 's4b_schedule_run' AND subject_key = ?",
        )
        .bind(run.run_id.as_str())
        .fetch_one(&mut self.connection)
        .await
        .unwrap();
        let entry: i64 = sqlx::query_scalar(
            "SELECT occurrence_ms FROM engine_due_entries
             WHERE work_kind = 's4b_schedule_run' AND subject_key = ?",
        )
        .bind(run.run_id.as_str())
        .fetch_one(&mut self.connection)
        .await
        .unwrap();
        assert_eq!(
            millis, entry,
            "the store and the run agree on when it is due"
        );
        EngineTime::from_timestamp_millis(millis).unwrap()
    }

    /// Every run of the schedule, newest first.
    async fn runs(&mut self) -> Vec<ScheduleRunRecord> {
        let mut tx = Lent(&mut self.connection);
        ScheduleService::new(&mut tx)
            .repository
            .list_runs(crate::s4b_schedule_repository::RunListRead {
                schedule: Some(&self.schedule),
                after: None,
                state: None,
                limit: 10,
                visibility: crate::s4b_schedule_repository::Visibility::for_actor(&owner(), None)
                    .unwrap(),
            })
            .await
            .unwrap()
    }

    async fn latest(&mut self) -> ScheduleRunRecord {
        self.runs().await.remove(0)
    }
}

/// The Central history as release 0.1.256 shipped it.
fn release_0_1_256() -> sqlx::migrate::Migrator {
    sqlx::migrate::Migrator::with_migrations(
        sqlx::migrate!("../fleet-storage-schema/migrations/central")
            .iter()
            .filter(|migration| migration.version <= 40)
            .cloned()
            .collect(),
    )
}

#[tokio::test]
async fn an_upgrade_keeps_a_late_start_that_waits_for_its_answer_moving() {
    // Its next recovery is due on its own, or its failed work waits for a later try.
    for waits_for_a_later_try in [false, true] {
        // Arrange: 0.1.256 recorded the 10:00 run seven minutes late and last asked for it at
        // 10:15, so it published 10:15:50.001 as the last moment, counted from 10:00.
        use central_engine_model::Machine;
        let mut connection = database(&release_0_1_256()).await;
        super::parity::seed_legacy(&mut connection, 1, "existingSession").await;
        let due = mark(0);
        let mut away = CentralAway {
            connection,
            due,
            schedule: operation_id(1).parse().unwrap(),
            ids: SequenceIds(20),
        };
        let mut run = away.latest().await;
        run.created_at = mark(7);
        run.updated_at = mark(7);
        let (starting, effects) = crate::ScheduleRunMachine::transition(
            &run,
            crate::ScheduleRunEvent::DispatchAttempt {
                mac: crate::MacConnection::Connected,
            },
            &mut Context {
                now: mark(7),
                ids: &mut away.ids,
            },
        )
        .unwrap();
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, crate::ScheduleRunEffect::SendStartToMac(_))),
            "seven minutes late still started"
        );
        ScheduleRepository {
            tx: &mut Lent(&mut away.connection),
        }
        .save_run(
            None,
            &crate::ScheduleRunRecord {
                run_id: operation_id(12).try_into().unwrap(),
                ..starting
            },
            None,
            None,
        )
        .await
        .unwrap();
        sqlx::query("DELETE FROM automation_schedule_runs WHERE run_id=?")
            .bind(run.run_id.as_str())
            .execute(&mut away.connection)
            .await
            .unwrap();
        let run = away.latest().await;
        let old_due = due + TimeDelta::milliseconds(950_001);
        let effective = if waits_for_a_later_try {
            old_due + TimeDelta::minutes(5)
        } else {
            old_due
        };
        sqlx::query("UPDATE automation_schedule_runs SET updated_at = ?")
            .bind(fleet_runtime_ports::stored_values::format_utc_millis(
                due + TimeDelta::minutes(15),
            ))
            .execute(&mut away.connection)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE engine_due_entries
             SET occurrence_ms = ?1, base_due_ms = ?1, effective_due_ms = ?2
             WHERE work_kind = 's4b_schedule_run'",
        )
        .bind(old_due.timestamp_millis())
        .bind(effective.timestamp_millis())
        .execute(&mut away.connection)
        .await
        .unwrap();
        assert_eq!(away.listed_due(&run).await, old_due);

        // Act
        sqlx::migrate!("../fleet-storage-schema/migrations/central")
            .run(&mut away.connection)
            .await
            .unwrap();

        // Assert: due one minute after it was last asked for, and the run takes that time.
        let new_due = due + TimeDelta::minutes(16);
        assert_eq!(away.listed_due(&run).await, new_due);
        let stored: i64 = sqlx::query_scalar(
            "SELECT effective_due_ms FROM engine_due_entries WHERE work_kind = 's4b_schedule_run'",
        )
        .fetch_one(&mut away.connection)
        .await
        .unwrap();
        let expected = if waits_for_a_later_try {
            effective
        } else {
            new_due
        };
        assert_eq!(stored, expected.timestamp_millis());
        let asked_again = away.progress(&run, true).await.expect("asked for again");
        assert!(asked_again.recovery);
    }
}

fn five_minutes(count: i32) -> TimeDelta {
    TimeDelta::minutes(5) * count
}

#[tokio::test]
async fn a_mark_reached_late_starts_its_run_and_a_lost_answer_is_asked_for_again() {
    for late in LATENESS {
        // Arrange
        let mut away = CentralAway::every(DAY).await;
        let back = away.due + late;

        // Act: Central is back, sends the start, and hears nothing.
        let first = away.fire(away.due, back, true).await;
        let run = away.latest().await;
        let again = away.progress(&run, true).await;

        // Assert
        let first = first.expect("the missed run starts");
        assert_eq!(
            first.due_at, away.due,
            "it is still the run of the missed mark"
        );
        assert_eq!(first.attempt, StartAttempt::AT_MARK);
        assert_eq!(
            again,
            Some(RunStart {
                recovery: true,
                ..first
            })
        );
        assert_eq!(
            away.latest().await.updated_at,
            back + STARTING_RECOVERY_TIMEOUT,
            "asked again one minute after the first try"
        );
    }
}

#[tokio::test]
async fn a_catch_up_start_nobody_confirms_ends_just_after_its_own_fifteen_minutes() {
    for late in LATENESS {
        // Arrange: Central is back two minutes after a five-minute mark, and the Mac goes away
        // with the start.
        let mut away = CentralAway::every(DAY).await;
        let back = away.due + late;
        let first_mark = back - TimeDelta::minutes(2);
        away.fire(away.due, back, true)
            .await
            .expect("the missed run starts");

        // Act: every time the store lists the run as due.
        let mut run = away.latest().await;
        while run.state.ended_at().is_none() {
            assert_eq!(away.progress(&run, false).await, None);
            run = away.latest().await;
        }

        // Assert
        assert_eq!(
            run.state,
            ScheduleRunState::StartUnconfirmed {
                expired_at: first_mark + TimeDelta::milliseconds(950_001)
            }
        );
    }
}

#[tokio::test]
async fn a_mark_reached_late_with_its_mac_offline_gets_all_three_retries() {
    for late in LATENESS {
        // Arrange: Central is back two minutes after a five-minute mark.
        let mut away = CentralAway::every(DAY).await;
        let back = away.due + late;
        let first_mark = back - TimeDelta::minutes(2);

        // Act
        assert_eq!(away.fire(away.due, back, false).await, None);

        // Assert: three retries, at the three marks after Central came back, then missed.
        for retry in 1..=3_u8 {
            let run = away.latest().await;
            assert_eq!(
                run.state,
                ScheduleRunState::Retrying {
                    retries_used: retry.try_into().unwrap(),
                    next_retry_at: first_mark + five_minutes(i32::from(retry)),
                    last_reason: StartFailureReason::MacOffline,
                }
            );
            assert_eq!(away.progress(&run, false).await, None);
        }
        let ended = away.latest().await;
        assert_eq!(
            ended.state,
            ScheduleRunState::Missed {
                missed_at: first_mark + five_minutes(3),
                reason: MissedReason::MacOffline,
            }
        );
        assert_eq!(ended.due_at, away.due);
        assert_eq!(
            away.runs().await.len(),
            1,
            "one catch-up for all missed marks"
        );
    }
}

#[tokio::test]
async fn an_ordinary_mark_never_starts_beside_a_catch_up_run_that_is_still_starting() {
    // Arrange: every five minutes; Central is back at 11:02 for the 10:00 mark.
    let mut away = CentralAway::every(300).await;
    let due = away.due;
    let back = due + TimeDelta::minutes(62);
    let first_mark = due + TimeDelta::minutes(60);
    away.fire(due, back, true)
        .await
        .expect("the catch-up starts");

    // Act: the next mark comes while the Mac has not answered, and one comes after its window.
    let beside = away
        .fire(
            first_mark + five_minutes(1),
            first_mark + five_minutes(1),
            true,
        )
        .await;
    let overlap = away.latest().await;
    for index in 2..=3 {
        away.fire(
            first_mark + five_minutes(index),
            first_mark + five_minutes(index),
            true,
        )
        .await;
    }
    let after = away
        .fire(
            first_mark + five_minutes(4),
            first_mark + five_minutes(4),
            true,
        )
        .await;

    // Assert
    assert_eq!(beside, None, "one run at a time");
    assert_eq!(
        overlap.state,
        ScheduleRunState::Missed {
            missed_at: first_mark + five_minutes(1),
            reason: MissedReason::PreviousRunStillRunning,
        }
    );
    assert_eq!(
        after.expect("ordinary runs go on").due_at,
        first_mark + five_minutes(4)
    );
    let catch_up = away.runs().await.pop().unwrap();
    assert_eq!(
        catch_up.state,
        ScheduleRunState::StartUnconfirmed {
            expired_at: first_mark + five_minutes(4)
        }
    );
}

#[tokio::test]
async fn after_the_catch_up_the_schedule_goes_on_at_its_ordinary_marks() {
    // Arrange: hourly, away over three marks.
    let mut away = CentralAway::every(HOUR).await;
    let due = away.due;
    let back = due + TimeDelta::minutes(3 * 60 + 20);

    // Act
    let caught_up = away.fire(due, back, false).await;
    let next: String =
        sqlx::query_scalar("SELECT next_due_at FROM automation_schedules WHERE automation_id = ?")
            .bind(away.schedule.as_str())
            .fetch_one(&mut away.connection)
            .await
            .unwrap();

    // Assert
    assert_eq!(caught_up, None);
    assert_eq!(at(&next), due + TimeDelta::hours(4));
    let runs = away.runs().await;
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs.first().unwrap().state,
        ScheduleRunState::Retrying {
            retries_used: 1.try_into().unwrap(),
            next_retry_at: due + TimeDelta::minutes(3 * 60 + 25),
            last_reason: StartFailureReason::MacOffline,
        }
    );
}

#[tokio::test]
async fn a_catch_up_for_a_closed_session_is_missed_at_once_and_the_schedule_goes_on() {
    use super::recovery::{PortableIds, set_portable_attachment, setup_portable_starting_run};

    // Arrange: every five minutes on a stored session. The first run has ended and the session
    // is closed; then Central is away for an hour.
    let portable = PortableIds::new(0x187);
    let (mut connection, mut ids, due, first, _) = setup_portable_starting_run(&portable).await;
    for outcome in [
        RunOutcome::Accepted { accepted_at: due },
        RunOutcome::Finished {},
    ] {
        let reported = ScheduleService::new(&mut Lent(&mut connection))
            .report_run_outcome(
                &portable.target_a.machine_id,
                None,
                &first.run_id,
                first.attempt,
                outcome,
                &mut Context {
                    now: due + TimeDelta::seconds(10),
                    ids: &mut ids,
                },
            )
            .await
            .unwrap();
        assert!(matches!(reported, RunReportResult::Recorded));
    }
    let mut away = CentralAway {
        connection,
        schedule: first.schedule_id.clone(),
        due: due + five_minutes(1),
        ids,
    };
    let session_state = async |away: &mut CentralAway, state: &str| {
        set_portable_attachment(
            &mut away.connection,
            &portable.central,
            &portable.machine_a,
            &portable.enroll_a,
            "sess-a",
            1,
            state,
        )
        .await;
    };
    session_state(&mut away, "closed").await;
    let back = due + TimeDelta::minutes(62);

    // Act
    let caught_up = away.fire(away.due, back, true).await;
    let missed = away.latest().await;
    session_state(&mut away, "active").await;
    let next_mark = due + TimeDelta::minutes(65);
    let next = away.fire(next_mark, next_mark, true).await;

    // Assert
    assert_eq!(caught_up, None);
    assert_eq!(missed.due_at, due + five_minutes(1));
    assert_eq!(
        missed.state,
        ScheduleRunState::Missed {
            missed_at: back,
            reason: MissedReason::SessionClosed,
        }
    );
    assert_eq!(next.expect("reopened, it runs again").due_at, next_mark);
}
