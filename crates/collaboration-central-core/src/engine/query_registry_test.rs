use super::*;
use central_engine_test_support::sqlite::{attempt, database, key, wake};
use sqlx::Row;
use sqlx::SqliteConnection;

#[test]
fn workspace_drains_describe_the_owner_due_list() {
    let _ = fleet_engine::check_timed_due_list!(WorkspaceDrains);
}

async fn alarm(connection: &mut SqliteConnection) -> (Option<i64>, Option<i64>) {
    let row = sqlx::query(ALARM_INPUTS)
        .fetch_one(connection)
        .await
        .unwrap();
    (
        row.try_get("on_grid_due").unwrap(),
        row.try_get("legacy_due").unwrap(),
    )
}

#[tokio::test]
async fn the_static_alarm_query_combines_machine_and_window_control_deadlines() {
    let mut connection =
        database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    assert_eq!(alarm(&mut connection).await, (None, None));
    wake(&mut connection, 2, "active", "1970-01-01T00:05:00.000Z").await;
    sqlx::query("INSERT INTO automation_schedules (automation_id,target,timing_rule,anchor_at,expires_at,evaluated_through_at,text,next_due_at,state,created_at,updated_at) VALUES (?,'target','timing','1970-01-01T00:00:00.000Z','1970-01-08T00:00:00.000Z',NULL,'automation','1970-01-01T00:07:00.000Z','active','1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')").bind(key(3)).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO mail_notification_windows VALUES (?,'recipient','1970-01-01T00:00:00.000Z','1970-01-01T00:15:00.000Z','1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')").bind(key(4)).execute(&mut connection).await.unwrap();
    assert_eq!(
        alarm(&mut connection).await,
        (Some(300_000), None),
        "a notice window is an on-grid subject"
    );
    attempt(
        &mut connection,
        12,
        "engine_source",
        "wake_timer",
        "failing",
        "statement_rejected",
    )
    .await;
    attempt(
        &mut connection,
        13,
        "notice_window",
        &key(4),
        "failing",
        "statement_rejected",
    )
    .await;
    assert_eq!(alarm(&mut connection).await, (Some(420_000), None));
    sqlx::query("UPDATE automation_schedules SET next_due_at='1970-01-01T00:20:00.000Z'")
        .execute(&mut connection)
        .await
        .unwrap();
    assert_eq!(
        alarm(&mut connection).await,
        (Some(600_000), None),
        "the window's own retry time"
    );
    sqlx::query("UPDATE engine_work_attempts SET state='retired'")
        .execute(&mut connection)
        .await
        .unwrap();
    assert_eq!(alarm(&mut connection).await, (Some(1_200_000), None));
    sqlx::query("UPDATE automation_schedules SET next_due_at='unreadable'")
        .execute(&mut connection)
        .await
        .unwrap();
    assert_eq!(alarm(&mut connection).await, (Some(0), None));
    sqlx::query("DELETE FROM signin_organization_identity")
        .execute(&mut connection)
        .await
        .unwrap();
    assert_eq!(alarm(&mut connection).await, (None, None));
}

/// V5.4: with test-support the query registers six kinds, the second test table
/// included, and still has no compound term.
#[cfg(feature = "test-support")]
#[tokio::test]
async fn the_test_support_alarm_query_registers_six_kinds_and_the_sixth_contributes() {
    let mut connection =
        database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    sqlx::query("INSERT INTO engine_alarm_only_items VALUES (?,'1970-01-01T00:15:00.000Z','waiting','1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')")
        .bind(key(2))
        .execute(&mut connection)
        .await
        .unwrap();
    assert_eq!(alarm(&mut connection).await, (Some(900_000), None));
}

#[cfg(feature = "test-support")]
#[test]
fn fixture_alarm_sql_describes_the_rows_executed_by_both_hosts() {
    let _ = sqlx::query_file!("../fleet-engine/src/queries/read_alarm_inputs.sql");
}

#[cfg(feature = "test-support")]
#[test]
fn fixture_due_list_describes_the_probe_view() {
    let _ = fleet_engine::check_timed_due_list!(Probes);
}

#[cfg(feature = "test-support")]
#[test]
fn indexed_alarm_adds_only_the_fixture_contributors_in_test_builds() {
    macro_rules! check_alarm {
        ($file:literal) => {
            sqlx::query_file!($file)
        };
    }
    let _ = fleet_engine::check_fixture_alarm_query!(check_alarm);
    let _ = fleet_engine::check_fixture_alarm_presence!(check_alarm);
}
