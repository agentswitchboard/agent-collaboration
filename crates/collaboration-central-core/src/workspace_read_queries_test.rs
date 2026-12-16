//! The inbox read in `inbox_queries.rs` reaches unread changes through each followed thread's
//! `(thread_id, position)` index and reads each mark once, so its work follows the unread
//! window, not the retained change history.
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use central_storage::{SqlValue, Statement};
use sqlx::{Connection, Row, SqliteConnection};
use workspace_model::WorkspaceOperation;

use super::read_statement;

const WORKSPACE: &str = "019a0000-0000-7000-8000-000000000006";
const READER: &str = "019a0000-0000-7000-8000-000000000001";
const THREADS: u64 = 100;
const FOLLOWED_THREADS: u64 = 10;
const UNREAD_WINDOW: u64 = 100;
const MARKED_THREAD: u64 = 0;
const MARKED_THREAD_AHEAD: u64 = 50;

fn thread_id(index: u64) -> String {
    format!("019a0000-0000-7000-8000-{:012x}", 100 + index)
}

/// One area, 100 threads of which the reader created the first ten, `history` changes cycling
/// over the threads, an inbox mark `UNREAD_WINDOW` behind the newest change, and a later mark
/// on the first followed thread.
async fn board(history: u64) -> SqliteConnection {
    let mut connection = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::workspace_migrator()
        .run(&mut connection)
        .await
        .unwrap();
    let seed = format!(
        r#"
INSERT INTO workspace_areas (area_id, name, description, state, created_at, updated_at, created_position)
VALUES ('019a0000-0000-7000-8000-000000000002', 'A', 'D', 'open', 't', 't', 1);
WITH RECURSIVE numbers(n) AS (VALUES(0) UNION ALL SELECT n + 1 FROM numbers WHERE n < {last_thread})
INSERT INTO workspace_threads (thread_id, area_id, title, creator, state, created_at, updated_at, created_position)
SELECT printf('019a0000-0000-7000-8000-%012x', 100 + n), '019a0000-0000-7000-8000-000000000002',
       'T', CASE WHEN n < {FOLLOWED_THREADS} THEN '{READER}' ELSE '019a0000-0000-7000-8000-000000000003' END,
       'open', 't', 't', n + 1
FROM numbers;
WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM numbers WHERE n < {history})
INSERT INTO workspace_changes (change_id, position, change_kind, item_kind, item_id, thread_id,
                               project_id, actor, subject_actor, role, created_at, updated_at)
SELECT printf('019a0000-0000-7000-8001-%012x', n), n, 'updated', 'thread',
       printf('019a0000-0000-7000-8000-%012x', 100 + (n % {THREADS})),
       printf('019a0000-0000-7000-8000-%012x', 100 + (n % {THREADS})),
       NULL, '{READER}', NULL, NULL, 't', 't'
FROM numbers;
INSERT INTO workspace_read_marks (read_mark_id, actor_identity_id, scope, through_position,
                                  created_at, updated_at)
VALUES ('019a0000-0000-7000-8000-000000000004', '{READER}', '{{"kind":"inbox"}}', {inbox_mark}, 't', 't'),
       ('019a0000-0000-7000-8000-000000000005', '{READER}',
        '{{"kind":"thread","thread_id":"{marked_thread}"}}', {thread_mark}, 't', 't');
"#,
        last_thread = THREADS - 1,
        inbox_mark = history - UNREAD_WINDOW,
        thread_mark = history - UNREAD_WINDOW + MARKED_THREAD_AHEAD,
        marked_thread = thread_id(MARKED_THREAD),
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(seed))
        .execute(&mut connection)
        .await
        .unwrap();
    connection
}

fn inbox_statement(limit: u32) -> Statement {
    let operation: WorkspaceOperation = serde_json::from_str(&format!(
        r#"{{"kind":"inbox","after":null,"limit":{limit}}}"#
    ))
    .unwrap();
    read_statement(
        &WORKSPACE.parse().unwrap(),
        &READER.parse().unwrap(),
        &operation,
    )
    .unwrap()
}

fn bound(
    sql: &str,
    args: Vec<SqlValue>,
) -> sqlx::query::Query<'_, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    args.into_iter().fold(
        sqlx::query(sqlx::AssertSqlSafe(sql)),
        |query, value| match value {
            SqlValue::Null => query.bind(None::<String>),
            SqlValue::Integer(value) => query.bind(i64::from(value)),
            SqlValue::Text(value) => query.bind(value),
            SqlValue::Blob(value) => query.bind(value),
        },
    )
}

/// The positions of the `change` rows the inbox read returns, oldest first.
async fn inbox_change_positions(connection: &mut SqliteConnection, limit: u32) -> Vec<u64> {
    let Statement { sql, args } = inbox_statement(limit);
    let rows = bound(sql, args).fetch_all(connection).await.unwrap();
    let mut positions: Vec<u64> = rows
        .iter()
        .filter(|row| row.get::<String, _>(0) == "change")
        .map(|row| {
            let payload: serde_json::Value =
                serde_json::from_str(&row.get::<String, _>(1)).unwrap();
            payload["position"].as_u64().unwrap()
        })
        .collect();
    positions.sort_unstable();
    positions
}

/// The unread followed changes, oldest first: past the inbox mark, on the first ten threads,
/// and on the marked thread only past its own later mark.
fn expected_unread(history: u64, page: usize) -> Vec<u64> {
    let inbox_mark = history - UNREAD_WINDOW;
    let thread_mark = inbox_mark + MARKED_THREAD_AHEAD;
    (inbox_mark + 1..=history)
        .filter(|position| {
            let thread = position % THREADS;
            thread < FOLLOWED_THREADS && (thread != MARKED_THREAD || *position > thread_mark)
        })
        .take(page)
        .collect()
}

#[tokio::test]
async fn the_inbox_plan_searches_changes_by_thread_and_reads_marks_without_correlated_lookups() {
    // Arrange
    let mut connection = board(1_200).await;
    let Statement { sql, args } = inbox_statement(5);
    let plan_sql = format!("EXPLAIN QUERY PLAN {sql}");

    // Act
    let rows = bound(&plan_sql, args)
        .fetch_all(&mut connection)
        .await
        .unwrap();

    // Assert
    let steps: Vec<(i64, i64, String)> = rows
        .iter()
        .map(|row| (row.get("id"), row.get("parent"), row.get("detail")))
        .collect();
    let detail_of = |id: i64| {
        steps
            .iter()
            .find(|(step, _, _)| *step == id)
            .map_or("", |(_, _, detail)| detail.as_str())
    };
    let plan = steps
        .iter()
        .map(|(_, _, detail)| detail.as_str())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(
        plan.contains("SEARCH c USING INDEX changes_by_thread (thread_id=? AND position>?)"),
        "unread changes come from each followed thread's index: {plan}"
    );
    // `c` and `x` are reserved for workspace_changes.
    let scans_change_log = |detail: &str| {
        let mut words = detail.split_whitespace();
        words.next() == Some("SCAN")
            && matches!(words.next(), Some("c" | "x" | "workspace_changes"))
    };
    for (_, parent, detail) in &steps {
        assert!(
            !scans_change_log(detail),
            "the read never scans the change log: `{detail}` in {plan}"
        );
        assert!(
            !(detail.contains("workspace_read_marks") && detail_of(*parent).contains("CORRELATED")),
            "read marks are joined once, never looked up per change: `{detail}` in {plan}"
        );
    }
}

#[tokio::test]
async fn inbox_work_follows_the_unread_window_not_the_retained_history() {
    // Arrange: the same unread window behind 1,200 and behind 12,000 retained changes.
    let mut short = board(1_200).await;
    let mut long = board(12_000).await;
    let page = 5;

    // Act
    let mut measured = Vec::new();
    for (history, connection) in [(1_200, &mut short), (12_000, &mut long)] {
        let instructions = Arc::new(AtomicUsize::new(0));
        let counter = instructions.clone();
        connection
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let positions = inbox_change_positions(connection, page).await;
        connection
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        measured.push((history, positions, instructions.load(Ordering::Relaxed)));
    }

    // Assert
    for (history, positions, _) in &measured {
        assert_eq!(
            positions,
            &expected_unread(*history, usize::try_from(page).unwrap() + 1),
            "the page and its lookahead are the oldest unread followed changes"
        );
    }
    let (short_work, long_work) = (measured[0].2, measured[1].2);
    eprintln!("inbox: {short_work} -> {long_work} instructions");
    assert!(
        long_work < short_work * 2,
        "ten times the retained history must not multiply the read's SQLite work: \
         {short_work} instructions at 1,200 changes, {long_work} at 12,000"
    );
}

#[tokio::test]
async fn both_inbox_scopes_surface_only_one_malformed_mark_for_the_reader() {
    let mut db = board(1_200).await;
    let other = "019a0000-0000-7000-8000-000000000003";
    for (serial, actor, scope) in [(7, other, "!"), (8, READER, "{"), (9, READER, "[")] {
        sqlx::query(
            "INSERT INTO workspace_read_marks (read_mark_id,actor_identity_id,scope,through_position,created_at,updated_at) VALUES (?1,?2,?3,1,'t','t')",
        )
        .bind(format!("019a0000-0000-7000-8000-{serial:012x}"))
        .bind(actor)
        .bind(scope)
        .execute(&mut db)
        .await
        .unwrap();
    }

    for thread_id in [None, Some(thread_id(0).parse().unwrap())] {
        let op = WorkspaceOperation::Inbox {
            thread_id,
            after: Some(1_200_u64.try_into().unwrap()),
            limit: 1.try_into().unwrap(),
        };
        let Statement { sql, args } =
            read_statement(&WORKSPACE.parse().unwrap(), &READER.parse().unwrap(), &op).unwrap();
        let rows = bound(sql, args).fetch_all(&mut db).await.unwrap();
        let mut malformed = Vec::new();
        for row in rows
            .iter()
            .filter(|row| row.get::<String, _>("row_kind") == "mark")
        {
            let mark: serde_json::Value =
                serde_json::from_str(&row.get::<String, _>("payload")).unwrap();
            assert_eq!(mark["actorIdentityId"], READER);
            let scope = mark["scope"].as_str().unwrap();
            if serde_json::from_str::<workspace_model::ReadScope>(scope).is_err() {
                malformed.push(scope.to_owned());
            }
        }
        assert_eq!(malformed.len(), 1, "{op:?}");
        assert!(matches!(malformed[0].as_str(), "{" | "["));
    }
}

async fn page_work(size: u64) -> Vec<usize> {
    use workspace_model::{ListCursor, ListOrder, ListQuery, PostScope};
    let mut db = board(1_200).await;
    let thread = thread_id(0);
    let seed = format!(
        r#"
WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n+1<{size})
INSERT INTO workspace_areas SELECT printf('019a0000-0000-7000-8010-%012x',n),'A','D','open','t','t',n+1 FROM seq;
WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<{size})
INSERT INTO workspace_posts SELECT printf('019a0000-0000-7000-8011-%012x',n),'{thread}','{READER}','Body','[]','t','t',n FROM seq;
WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<{size})
INSERT INTO workspace_thread_members SELECT printf('019a0000-0000-7000-8012-%012x',n),'{thread}',printf('019a0000-0000-7000-8013-%012x',n),'participant',1,NULL,'t','t',n FROM seq;"#
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(seed))
        .execute(&mut db)
        .await
        .unwrap();
    let newest = ListOrder::NewestFirst;
    let areas = ListQuery::Areas {
        include_archived: false,
    };
    let mut counts = vec![];
    for (query, order) in [
        (areas.clone(), newest),
        (areas, ListOrder::OldestFirst),
        (
            ListQuery::Posts {
                scope: PostScope::Thread {
                    thread_id: thread.parse().unwrap(),
                },
            },
            newest,
        ),
        (
            ListQuery::ThreadMembers {
                thread_id: thread.parse().unwrap(),
                include_left: false,
            },
            newest,
        ),
    ] {
        let cursor = ListCursor::start(order).continue_past((size / 2).try_into().unwrap());
        let Statement { sql, args } = read_statement(
            &WORKSPACE.parse().unwrap(),
            &READER.parse().unwrap(),
            &WorkspaceOperation::List {
                query,
                cursor,
                limit: 5.try_into().unwrap(),
            },
        )
        .unwrap();
        let work = Arc::new(AtomicUsize::new(0));
        let count = work.clone();
        db.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                count.fetch_add(1, Ordering::Relaxed);
                true
            });
        let rows = bound(sql, args).fetch_all(&mut db).await.unwrap();
        db.lock_handle().await.unwrap().remove_progress_handler();
        assert_eq!(
            rows.iter()
                .filter(|row| row.get::<String, _>("row_kind") == "listed")
                .count(),
            6
        );
        counts.push(work.load(Ordering::Relaxed));
    }
    counts
}

#[tokio::test]
async fn indexed_pages_do_not_walk_the_discarded_prefix() {
    let short = page_work(1_200).await;
    let long = page_work(12_000).await;
    for ((name, short), long) in [
        "areas descending",
        "areas ascending",
        "thread posts",
        "thread members",
    ]
    .into_iter()
    .zip(short)
    .zip(long)
    {
        eprintln!("{name}: {short} -> {long} instructions");
        assert!(long < short * 2, "{name}: {short} -> {long}");
    }
}
