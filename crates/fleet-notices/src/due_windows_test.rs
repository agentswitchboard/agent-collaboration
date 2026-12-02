use super::NOTICE_WINDOW_LIST;
use central_engine_test_support::sqlite::{attempt, database, key};
use sqlx::{Row, SqliteConnection};

#[expect(
    clippy::unwrap_used,
    reason = "fixture setup failures must fail the calling test"
)]
async fn window(connection: &mut SqliteConnection, number: u32, due: &str) {
    sqlx::query("INSERT INTO mail_notification_windows VALUES (?,?,'1970-01-01T00:00:00.000Z',?,'1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')")
        .bind(key(number))
        .bind(key(number + 100))
        .bind(due)
        .execute(connection)
        .await
        .unwrap();
}

#[tokio::test]
async fn each_window_is_its_own_subject_and_a_retired_one_leaves_the_list() {
    let mut connection = database(&sqlx::migrate!(
        "../fleet-storage-schema/migrations/central"
    ))
    .await;
    window(&mut connection, 2, "1970-01-01T00:05:00.000Z").await;
    window(&mut connection, 3, "unreadable").await;
    window(&mut connection, 4, "1970-01-01T00:05:00.000Z").await;
    window(&mut connection, 5, "1970-01-01T00:05:00.000Z").await;
    attempt(
        &mut connection,
        12,
        "notice_window",
        &key(2),
        "failing",
        "corrupt_row",
    )
    .await;
    attempt(
        &mut connection,
        14,
        "notice_window",
        &key(4),
        "retired",
        "corrupt_row",
    )
    .await;

    let rows = sqlx::query(NOTICE_WINDOW_LIST)
        .bind(600_000_i64)
        .bind(251_i64)
        .fetch_all(&mut connection)
        .await
        .unwrap();

    let selected: Vec<(String, i64, i64)> = rows
        .into_iter()
        .map(|row| {
            (
                row.get("subject_key?: String"),
                row.get("occurrence_ms!: i64"),
                row.get("effective_due_ms!: i64"),
            )
        })
        .collect();
    assert_eq!(
        selected,
        vec![
            (key(3), 0, 0),
            (key(5), 300_000, 300_000),
            (key(2), 300_000, 600_000)
        ]
    );
}

#[test]
fn read_due_notice_windows_describes_the_owner_query() {
    let _ = fleet_engine::check_timed_due_list!(NoticeWindows);
}
