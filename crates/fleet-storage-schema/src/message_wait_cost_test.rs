//! SQLITE-COST-01: each message wait statement addresses a single direct message.
use super::central_migrator;
use sqlx::{Connection, Row, SqliteConnection};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const REPORT: &str = include_str!("../../fleet-mail/src/queries/report_message_wait.sql");
const READ: &str = include_str!("../../fleet-mail/src/queries/read_message_wait.sql");
const MACHINE: &str = "019f0000-0000-7000-8000-000000000010";
const MESSAGE: &str = "019f0000-0000-7000-8001-000000000100";
const OBSERVED: &str = "2026-12-25T14:18:00.000Z";

async fn measure(rows: i64) -> [usize; 2] {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    central_migrator().run(&mut db).await.unwrap();
    sqlx::query(
        "INSERT INTO login_machines(machine_id,label,state,created_at,updated_at)
        VALUES (?1,'Mac','enrolled',?2,?2)",
    )
    .bind(MACHINE)
    .bind(OBSERVED)
    .execute(&mut db)
    .await
    .unwrap();
    sqlx::query(
        "WITH RECURSIVE numbers(n) AS (
            SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n < ?1
        ) INSERT INTO mail_messages(message_id, sender, target_machine_id, target_session,
            message_kind, body, state, created_at, updated_at, delivered_arrived_at,
            delivery_window_ends_at, cancel_due_at, sender_request_id)
        SELECT printf('019f0000-0000-7000-8001-%012d',n), 'sender', ?2, 'recipient',
            'direct', 'body', 'delivered', ?3, ?3, ?3,
            '2026-12-25T14:32:00.000Z','2026-12-25T14:35:00.000Z',
            printf('019f0000-0000-7000-8002-%012d',n) FROM numbers",
    )
    .bind(rows)
    .bind(MACHINE)
    .bind("2026-12-25T14:17:00.000Z")
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM mail_messages")
            .fetch_one(&mut db)
            .await
            .unwrap(),
        rows
    );

    let mut counts = [0; 2];
    for (index, (name, plan)) in [
        (
            "report",
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!("../../fleet-mail/src/queries/report_message_wait.sql")
            ),
        ),
        (
            "read",
            concat!(
                "EXPLAIN QUERY PLAN ",
                include_str!("../../fleet-mail/src/queries/read_message_wait.sql")
            ),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let steps = sqlx::query(plan).fetch_all(&mut db).await.unwrap();
        assert_eq!(steps.len(), 1);
        let detail = steps[0].get::<String, _>("detail");
        assert!(
            detail.starts_with(
                "SEARCH mail_messages USING INDEX sqlite_autoindex_mail_messages_1 (message_id=?)"
            ),
            "{detail}"
        );
        let instructions = Arc::new(AtomicUsize::new(0));
        let counter = instructions.clone();
        db.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        if index == 0 {
            let result = sqlx::query(REPORT)
                .bind("busy")
                .bind(OBSERVED)
                .bind(MESSAGE)
                .bind(MACHINE)
                .bind(OBSERVED)
                .execute(&mut db)
                .await
                .unwrap();
            assert_eq!(result.rows_affected(), 1);
        } else {
            let row = sqlx::query(READ)
                .bind(MESSAGE)
                .fetch_one(&mut db)
                .await
                .unwrap();
            assert_eq!(row.get::<String, _>("wait_reason"), "busy");
            assert_eq!(row.get::<String, _>("wait_reason_at"), OBSERVED);
        }
        db.lock_handle().await.unwrap().remove_progress_handler();
        counts[index] = instructions.load(Ordering::Relaxed);
        assert!(counts[index] > 0);
        eprintln!("{name} rows={rows} steps={} {detail}", counts[index]);
    }
    counts
}

#[tokio::test]
async fn reporting_and_reading_a_wait_have_constant_primary_key_cost() {
    assert_eq!(measure(100).await, measure(5_000).await);
}
