use super::*;
use central_engine_test_support::sqlite::{attempt, database};
use fleet_engine::{DueOwnerTiming, DueTableChange, plan_due_table_change};
use sqlx::SqliteConnection;

#[test]
fn the_wake_offer_expiry_fits_the_owning_schema() -> Result<(), Box<dyn std::error::Error>> {
    let message: MessageId = "019f0000-0000-7000-8000-000000000021".parse()?;
    let now: Timestamp = "2030-01-01T00:00:00Z".parse()?;
    macro_rules! check {
        ($file:literal, $($arg:expr),+) => { sqlx::query_file!($file, $($arg),+) };
    }
    let _ = wake_offer_expiry!(check, message, now);
    Ok(())
}

#[test]
fn the_expiry_changes_exactly_the_one_offer_and_retires_its_expiry_entry()
-> Result<(), Box<dyn std::error::Error>> {
    // Arrange
    let message: MessageId = "019f0000-0000-7000-8000-000000000022".parse()?;
    let now: Timestamp = "2030-01-01T00:00:00Z".parse()?;

    // Act
    let statements = plan_wake_offer_expiry(&message, now)?;

    // Assert: the guarded cancel comes first and must change exactly one row; the rest clears
    // the message's own expiry entry and that entry's attempt history.
    let [cancel, clear, removal @ ..] = statements.as_slice() else {
        return Err("expected the cancel, the attempt clear and the entry removal".into());
    };
    if cancel.expect != RowExpectation::Exactly(1) {
        return Err(format!("the cancel must change one row, got {:?}", cancel.expect).into());
    }
    if !cancel.statement.sql.contains("state='queued'") {
        return Err("the cancel must touch only a queued offer".into());
    }
    if !clear.statement.sql.contains("engine_work_attempts") {
        return Err("the expiry entry's attempt history must be cleared".into());
    }
    if removal.is_empty() {
        return Err("the offer's own expiry entry must be removed".into());
    }
    Ok(())
}

/// Applies `statements` as one owner's plan, refusing any that changed rows it must not.
async fn apply(connection: &mut SqliteConnection, statements: Vec<GuardedStatement>) {
    for guarded in statements {
        let mut query = sqlx::query(guarded.statement.sql);
        for arg in guarded.statement.args {
            query = match arg {
                SqlValue::Text(value) => query.bind(value),
                SqlValue::Integer(value) => query.bind(value.get()),
                SqlValue::Null | SqlValue::Blob(_) => panic!("unexpected bind in the plan"),
            };
        }
        let changed = query
            .execute(&mut *connection)
            .await
            .unwrap()
            .rows_affected();
        assert!(guarded.expect.admits(changed), "{}", guarded.statement.sql);
    }
}

async fn count(connection: &mut SqliteConnection, sql: &'static str, message: &MessageId) -> i64 {
    sqlx::query_scalar(sql)
        .bind(message.as_str())
        .fetch_one(connection)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_expiry_settles_the_offer_and_clears_a_failed_expiry_attempt_with_its_entry() {
    // Arrange: a queued wake offer whose window ended at 10:00, its expiry entry, and that
    // entry's attempt record from an expiry that failed before.
    let mut connection = database(&sqlx::migrate!(
        "../fleet-storage-schema/migrations/central"
    ))
    .await;
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut connection)
        .await
        .unwrap();
    let message: MessageId = "019f0000-0000-7000-8000-000000000023".parse().unwrap();
    let created: Timestamp = "2030-01-01T10:00:00Z".parse().unwrap();
    let window = created + chrono::Duration::hours(24);
    sqlx::query("INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,created_at,updated_at,delivery_window_ends_at) VALUES (?1,'central','019f0000-0000-7000-8000-000000000024','target','wake','{}','queued',?2,?2,?3)")
        .bind(message.as_str()).bind(format_utc_millis(created)).bind(format_utc_millis(window))
        .execute(&mut connection).await.unwrap();
    let entry = DueItemKey {
        kind: DueKind::SystemMessageExpiry,
        subject: InstanceKey(message.to_string()),
    };
    let publish = DueTableChange::PublishItem(DueOwnerTiming::at(entry, window).unwrap());
    apply(
        &mut connection,
        plan_due_table_change(&publish, created)
            .unwrap()
            .into_batch()
            .statements,
    )
    .await;
    attempt(
        &mut connection,
        25,
        "system_message_expiry",
        message.as_str(),
        "failing",
        "corrupt_row",
    )
    .await;

    // Act: the delivery's due row expires the offer at its window end.
    apply(
        &mut connection,
        plan_wake_offer_expiry(&message, window).unwrap(),
    )
    .await;

    // Assert: the offer is expired, and neither its expiry entry nor a failing or retired
    // expiry attempt is left for engine health to report.
    let (state, reason): (String, Option<String>) =
        sqlx::query_as("SELECT state, failure_reason FROM mail_messages WHERE message_id=?")
            .bind(message.as_str())
            .fetch_one(&mut connection)
            .await
            .unwrap();
    assert_eq!(
        (state.as_str(), reason.as_deref()),
        ("cancelled", Some("expired24Hours"))
    );
    let entries = "SELECT COUNT(*) FROM engine_due_entries WHERE work_kind='system_message_expiry' AND subject_key=?";
    assert_eq!(count(&mut connection, entries, &message).await, 0);
    let attempts = "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='system_message_expiry' AND subject_key=? AND state IN ('failing','retired')";
    assert_eq!(count(&mut connection, attempts, &message).await, 0);
}
