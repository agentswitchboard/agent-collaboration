use super::{StoredThread, decode_thread, integer};
use central_link_protocol::person_link_rpc::PersonBoardThreadState;
use central_storage::{CorruptReason, ReadOutcome, SqlValue, StoreFailure};

const THREAD: &str = "019ac1b0-0000-7000-8000-000000000001";
const POST_AT: &str = "2026-01-01T00:00:01.234Z";
const ACTIVITY_MS: i64 = 1_767_225_601_234;

fn decode_summary(
    count: i64,
    last_post_at: Option<&str>,
    preview: Option<&str>,
) -> Result<StoredThread, StoreFailure> {
    let optional_text =
        |value: Option<&str>| value.map_or(SqlValue::Null, |text| SqlValue::Text(text.to_owned()));
    let rows = ReadOutcome {
        columns: [
            "thread_id",
            "title",
            "state",
            "post_count",
            "last_post_at",
            "last_post_preview",
            "last_activity_at_ms",
            "seated",
        ]
        .map(str::to_owned)
        .to_vec(),
        rows: vec![vec![
            SqlValue::Text(THREAD.to_owned()),
            SqlValue::Text("Release".to_owned()),
            SqlValue::Text("open".to_owned()),
            integer(count)?,
            optional_text(last_post_at),
            optional_text(preview),
            integer(ACTIVITY_MS)?,
            SqlValue::Text("[]".to_owned()),
        ]],
    };
    decode_thread(&rows, &rows.rows[0])
}

#[track_caller]
fn assert_inconsistent_count(result: Result<StoredThread, StoreFailure>) {
    assert_eq!(
        result.err(),
        Some(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: "workspace_threads.post_count".to_owned(),
            },
        })
    );
}

#[test]
fn populated_thread_rejects_missing_post_time() {
    assert_inconsistent_count(decode_summary(1, None, Some("Ready")));
}

#[test]
fn populated_thread_rejects_missing_preview() {
    assert_inconsistent_count(decode_summary(1, Some(POST_AT), None));
}

#[test]
fn empty_thread_rejects_a_post_time() {
    assert_inconsistent_count(decode_summary(0, Some(POST_AT), None));
}

#[test]
fn empty_thread_rejects_a_preview() {
    assert_inconsistent_count(decode_summary(0, None, Some("Ready")));
}

#[test]
fn empty_thread_keeps_creation_activity_without_post_details() {
    let thread = decode_summary(0, None, None).unwrap();

    assert_eq!(thread.thread_id.as_str(), THREAD);
    assert_eq!(thread.title.as_str(), "Release");
    assert_eq!(thread.state, PersonBoardThreadState::Active);
    assert_eq!(thread.post_count, 0);
    assert_eq!(thread.last_activity_at_ms, ACTIVITY_MS);
    assert_eq!(thread.last_post_at_ms, None);
    assert_eq!(thread.last_post_preview, None);
    assert!(thread.seated.is_empty());
}

#[test]
fn populated_thread_keeps_both_post_details() {
    let thread = decode_summary(2, Some(POST_AT), Some("Ready")).unwrap();

    assert_eq!(thread.thread_id.as_str(), THREAD);
    assert_eq!(thread.title.as_str(), "Release");
    assert_eq!(thread.state, PersonBoardThreadState::Active);
    assert_eq!(thread.post_count, 2);
    assert_eq!(thread.last_activity_at_ms, ACTIVITY_MS);
    assert_eq!(thread.last_post_at_ms, Some(1_767_225_601_234));
    assert_eq!(thread.last_post_preview.as_deref(), Some("Ready"));
    assert!(thread.seated.is_empty());
}

use super::{
    POSTS_ASCENDING_AFTER_CURSOR_SQL, POSTS_ASCENDING_FIRST_PAGE_SQL,
    POSTS_DESCENDING_AFTER_CURSOR_SQL, POSTS_DESCENDING_FIRST_PAGE_SQL,
};
use sqlx::{Connection, Row, SqliteConnection};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn post_id(n: i64) -> String {
    format!("019ac1b0-0000-7000-8001-{n:012x}")
}

async fn populated_thread(size: i64) -> SqliteConnection {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::workspace_migrator()
        .run(&mut db)
        .await
        .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("
        INSERT INTO workspace_areas VALUES ('019ac1b0-0000-7000-8000-000000000002','A','D','open','t','t',1);
        INSERT INTO workspace_threads(thread_id,area_id,title,creator,state,created_at,updated_at,created_position)
            VALUES ('{THREAD}','019ac1b0-0000-7000-8000-000000000002','Title','019ac1b0-0000-7000-8000-000000000003','open','t','t',1);
        WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<{size})
        INSERT INTO workspace_posts SELECT printf('019ac1b0-0000-7000-8001-%012x',n),'{THREAD}',
            '019ac1b0-0000-7000-8000-000000000003','Post','[]','{POST_AT}','t',{size}+1-n FROM seq;
    "))).execute(&mut db).await.unwrap();
    db
}

#[tokio::test]
async fn board_post_pages_keep_their_thread_local_id_order() {
    let mut db = populated_thread(4).await;
    for (sql, keys) in [
        (POSTS_ASCENDING_FIRST_PAGE_SQL, "thread_id=?"),
        (POSTS_DESCENDING_FIRST_PAGE_SQL, "thread_id=?"),
        (
            POSTS_ASCENDING_AFTER_CURSOR_SQL,
            "thread_id=? AND post_id>?",
        ),
        (
            POSTS_DESCENDING_AFTER_CURSOR_SQL,
            "thread_id=? AND post_id<?",
        ),
    ] {
        let details = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .fetch_all(&mut db)
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.get::<String, _>("detail"))
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(
            details.contains(&format!(
                "SEARCH workspace_posts USING INDEX posts_by_thread ({keys})"
            )),
            "{details}"
        );
        assert!(!details.contains("TEMP B-TREE FOR ORDER BY"), "{details}");
    }
}

async fn page_ids(
    db: &mut SqliteConnection,
    sql: &'static str,
    cursor: Option<&str>,
) -> Vec<String> {
    let query = sqlx::query(sql).bind(THREAD);
    let query = match cursor {
        Some(id) => query.bind(id),
        None => query,
    };
    query
        .bind(2_i64)
        .fetch_all(db)
        .await
        .unwrap()
        .iter()
        .map(|r| r.get("post_id"))
        .collect()
}

#[tokio::test]
async fn post_pages_resume_strictly_past_the_last_id_in_each_direction() {
    let mut db = populated_thread(4).await;
    for (first, after, order) in [
        (
            POSTS_ASCENDING_FIRST_PAGE_SQL,
            POSTS_ASCENDING_AFTER_CURSOR_SQL,
            [1, 2, 3, 4],
        ),
        (
            POSTS_DESCENDING_FIRST_PAGE_SQL,
            POSTS_DESCENDING_AFTER_CURSOR_SQL,
            [4, 3, 2, 1],
        ),
    ] {
        let page = page_ids(&mut db, first, None).await;
        let next = page_ids(&mut db, after, Some(&page[1])).await;
        assert_eq!(page, [post_id(order[0]), post_id(order[1])]);
        assert_eq!(next, [post_id(order[2]), post_id(order[3])]);
        assert!(page_ids(&mut db, after, Some(&next[1])).await.is_empty());
    }
}

#[tokio::test]
async fn deep_post_cursors_seek_in_both_directions() {
    let mut short = populated_thread(200).await;
    let mut long = populated_thread(2000).await;
    for (sql, step) in [
        (POSTS_ASCENDING_AFTER_CURSOR_SQL, 1),
        (POSTS_DESCENDING_AFTER_CURSOR_SQL, -1),
    ] {
        let mut work = Vec::new();
        for (db, middle) in [(&mut short, 100), (&mut long, 1000)] {
            let instructions = Arc::new(AtomicUsize::new(0));
            let counter = instructions.clone();
            db.lock_handle()
                .await
                .unwrap()
                .set_progress_handler(1, move || {
                    counter.fetch_add(1, Ordering::Relaxed);
                    true
                });
            let ids = page_ids(db, sql, Some(&post_id(middle))).await;
            db.lock_handle().await.unwrap().remove_progress_handler();
            assert_eq!(ids, [post_id(middle + step), post_id(middle + step * 2)]);
            work.push(instructions.load(Ordering::Relaxed));
        }
        eprintln!("post step {step} instructions {work:?}");
        assert!(work[0] > 0 && work[1] < work[0] * 2, "{sql}: {work:?}");
    }
}
