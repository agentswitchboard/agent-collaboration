//! Compare the owner statements on real SQLite, with the production foreign keys enabled.
#![cfg(test)]
use super::cancellation_statements;
use central_engine_test_support::sqlite::{database, key};
use central_storage::{GuardedStatement, SqlValue};
use fleet_engine::DueKind;
use fleet_runtime_ports::guarded_statements::{any, text};
use hegel::generators as gs;
use sqlx::{Connection, Row, SqliteConnection};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use workspace_model::{ActorIdentityId, ThreadId, WorkspaceId};

const STAMP: &str = "2026-12-24T12:00:00.000Z";

// Frozen SQL and bindings from 77e1bb1d4. Run these on the same rows as the new plan.
macro_rules! windows_emptied_by_cancellation {
    () => {
        "SELECT w.window_id FROM mail_notification_windows w WHERE (?3 IS NULL OR w.recipient_actor=?3) AND EXISTS(SELECT 1 FROM mail_notification_window_items i WHERE i.window_id=w.window_id AND i.workspace_id=?1 AND i.thread_id IS ?2) AND NOT EXISTS(SELECT 1 FROM mail_notification_window_items j WHERE j.window_id=w.window_id AND NOT (j.workspace_id=?1 AND j.thread_id IS ?2))"
    };
}

fn original_statements(
    workspace: &WorkspaceId,
    thread: &ThreadId,
    recipient: Option<&workspace_model::ActorIdentityId>,
) -> Vec<GuardedStatement> {
    let recipient = || recipient.map_or(SqlValue::Null, text);
    let emptied = || {
        vec![
            text(workspace),
            text(thread),
            recipient(),
            text(DueKind::NoticeWindow.tag()),
        ]
    };
    vec![
        any("PRAGMA defer_foreign_keys = ON", vec![]),
        any(
            concat!(
                "DELETE FROM engine_due_entries WHERE work_kind=?4 AND entry_role='item' AND subject_key IN (",
                windows_emptied_by_cancellation!(),
                ")"
            ),
            emptied(),
        ),
        any(
            concat!(
                "DELETE FROM engine_work_attempts WHERE machine_kind=?4 AND subject_key IN (",
                windows_emptied_by_cancellation!(),
                ")"
            ),
            emptied(),
        ),
        any(
            concat!(
                "DELETE FROM mail_notification_windows WHERE window_id IN (",
                windows_emptied_by_cancellation!(),
                ")"
            ),
            vec![text(workspace), text(thread), recipient()],
        ),
        any(
            "DELETE FROM mail_notification_window_items WHERE workspace_id=? AND thread_id=? AND (? IS NULL OR window_id IN (SELECT window_id FROM mail_notification_windows WHERE recipient_actor=?) OR window_id NOT IN (SELECT window_id FROM mail_notification_windows))",
            vec![text(workspace), text(thread), recipient(), recipient()],
        ),
    ]
}

async fn open_store() -> SqliteConnection {
    let mut db = database(&sqlx::migrate!(
        "../fleet-storage-schema/migrations/central"
    ))
    .await;
    let enabled: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(enabled, 1);
    db
}

async fn apply(db: &mut SqliteConnection, statements: &[GuardedStatement]) {
    let mut tx = db.begin().await.unwrap();
    for guarded in statements {
        let mut query = sqlx::query(guarded.statement.sql);
        for arg in &guarded.statement.args {
            query = match arg {
                SqlValue::Text(value) => query.bind(value.as_str()),
                SqlValue::Null => query.bind(None::<String>),
                other => panic!("unexpected cancellation argument {other:?}"),
            };
        }
        let result = query.execute(&mut *tx).await.unwrap();
        assert!(guarded.expect.admits(result.rows_affected()));
    }
    tx.commit().await.unwrap();
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Attempt {
    Absent,
    Waiting,
    Retired,
}

struct WindowSeed {
    due: bool,
    attempt: Attempt,
    // Workspace and optional thread; each item gets its own change.
    items: Vec<(u32, Option<u32>)>,
}

async fn seed(db: &mut SqliteConnection, windows: &[WindowSeed]) {
    for (index, window) in windows.iter().enumerate() {
        let n = u32::try_from(index).unwrap();
        let id = key(100 + n);
        sqlx::query("INSERT INTO mail_notification_windows VALUES (?1,?2,?3,?3,?3,?3)")
            .bind(&id)
            .bind(key(200 + n))
            .bind(STAMP)
            .execute(&mut *db)
            .await
            .unwrap();
        if window.due {
            sqlx::query(
                "INSERT INTO engine_due_entries VALUES (?1,'notice_window','item',?2,1,1,?3,?4,?4)",
            )
            .bind(key(300 + n))
            .bind(&id)
            .bind((window.attempt != Attempt::Retired).then_some(1_i64))
            .bind(STAMP)
            .execute(&mut *db)
            .await
            .unwrap();
        }
        if window.attempt != Attempt::Absent {
            let retired = window.attempt == Attempt::Retired;
            sqlx::query("INSERT INTO engine_work_attempts VALUES (?1,'notice_window',?2,?3,2,?4,'corrupt_row','due_at',?5,?5,?6,?5,?5)")
                .bind(key(400+n))
                .bind(&id)
                .bind(if retired { "retired" } else { "failing" })
                .bind((!retired).then_some(STAMP))
                .bind(STAMP)
                .bind(retired.then_some(STAMP))
                .execute(&mut *db).await.unwrap();
        }
        for (offset, (workspace, thread)) in window.items.iter().enumerate() {
            let item = n * 10 + u32::try_from(offset).unwrap();
            sqlx::query("INSERT INTO mail_notification_window_items VALUES (?1,?2,?3,?4,?5,?6,?6)")
                .bind(key(500 + item))
                .bind(&id)
                .bind(key(*workspace))
                .bind(thread.map(key))
                .bind(key(700 + item))
                .bind(STAMP)
                .execute(&mut *db)
                .await
                .unwrap();
        }
    }
}

async fn snapshot(db: &mut SqliteConnection) -> Vec<Vec<String>> {
    let mut tables = Vec::new();
    for sql in [
        "SELECT json_array(window_id,recipient_actor,first_activity_at,due_at,created_at,updated_at) FROM mail_notification_windows ORDER BY window_id",
        "SELECT json_array(window_item_id,window_id,workspace_id,thread_id,change_id,created_at,updated_at) FROM mail_notification_window_items ORDER BY window_item_id",
        "SELECT json_array(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at) FROM engine_due_entries ORDER BY due_entry_id",
        "SELECT json_array(attempt_id,machine_kind,subject_key,state,failure_count,next_try_at,last_failure,last_failure_detail,first_failed_at,last_failed_at,retired_at,created_at,updated_at) FROM engine_work_attempts ORDER BY attempt_id",
    ] {
        tables.push(sqlx::query_scalar(sql).fetch_all(&mut *db).await.unwrap());
    }
    tables
}

// The old plan leaves an already stranded member window untouched. Adjust the
// reference by its seeded key only, without using the production predicate.
async fn remove_stranded_reference(db: &mut SqliteConnection, index: u32, attempt: Attempt) {
    let id = key(100 + index);
    let record = sqlx::query(
        "DELETE FROM engine_work_attempts WHERE machine_kind='notice_window' AND subject_key=?",
    )
    .bind(&id)
    .execute(&mut *db)
    .await
    .unwrap();
    assert_eq!(
        record.rows_affected(),
        u64::from(attempt != Attempt::Absent)
    );
    let window = sqlx::query("DELETE FROM mail_notification_windows WHERE window_id=?")
        .bind(id)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(window.rows_affected(), 1);
}

async fn clear_comparison_rows(db: &mut SqliteConnection) {
    sqlx::raw_sql(
        "DELETE FROM mail_notification_window_items;
         DELETE FROM mail_notification_windows;
         DELETE FROM engine_due_entries;
         DELETE FROM engine_work_attempts;",
    )
    .execute(&mut *db)
    .await
    .unwrap();
    assert!(snapshot(db).await.iter().all(Vec::is_empty));
}

#[test]
fn cancellation_matches_the_old_rows_except_for_an_empty_unscheduled_member_window() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut old = runtime.block_on(open_store());
    let mut new = runtime.block_on(open_store());
    hegel::Hegel::new(|case| {
        runtime.block_on(compare_cancellations(case, &mut old, &mut new));
    })
    .settings(hegel::Settings::new().test_cases(48).database_key(concat!(
        module_path!(),
        "::cancellation_matches_the_old_rows_except_for_an_empty_unscheduled_member_window",
    )))
    .run();
}

async fn compare_cancellations(
    case: hegel::TestCase,
    old: &mut SqliteConnection,
    new: &mut SqliteConnection,
) {
    let draw = |max| case.draw(gs::integers::<u32>().min_value(0).max_value(max));
    let mut windows: Vec<_> = (0..=draw(7))
        .map(|_| WindowSeed {
            due: case.draw(gs::booleans()),
            attempt: case.draw(gs::sampled_from(vec![
                Attempt::Absent,
                Attempt::Waiting,
                Attempt::Retired,
            ])),
            items: (0..draw(6))
                .map(|_| {
                    let thread = match draw(3) {
                        0 => None,
                        1 => Some(11),
                        _ => Some(10),
                    };
                    (2 + draw(1), thread)
                })
                .collect(),
        })
        .collect();
    // The first cancellation always targets a stranded window with a record.
    // A second cancellation in the same transaction can empty a retired window.
    let stranded = u32::try_from(windows.len()).unwrap();
    let stranded_member: ActorIdentityId = key(200 + stranded).parse().unwrap();
    let stranded_attempt = case.draw(gs::sampled_from(vec![Attempt::Waiting, Attempt::Retired]));
    windows.push(WindowSeed {
        due: false,
        attempt: stranded_attempt,
        items: vec![],
    });
    let matching_member: ActorIdentityId = key(201 + stranded).parse().unwrap();
    windows.push(WindowSeed {
        due: true,
        attempt: Attempt::Retired,
        items: vec![(2, Some(10))],
    });
    windows.push(WindowSeed {
        due: true,
        attempt: Attempt::Waiting,
        items: vec![(3, Some(10)), (2, None)],
    });
    let workspace = key(2).parse().unwrap();
    let thread = key(10).parse().unwrap();
    let member = key(200).parse().unwrap();
    for recipient in [Some(&member), Some(&matching_member), None] {
        clear_comparison_rows(old).await;
        clear_comparison_rows(new).await;
        seed(old, &windows).await;
        seed(new, &windows).await;
        let reached: (i64, i64) = sqlx::query_as(
            "SELECT
             (SELECT COUNT(*) FROM mail_notification_windows w
              JOIN engine_work_attempts a ON a.subject_key=w.window_id AND a.machine_kind='notice_window'
              WHERE w.recipient_actor=?1
                AND NOT EXISTS (SELECT 1 FROM mail_notification_window_items WHERE window_id=w.window_id)
                AND NOT EXISTS (SELECT 1 FROM engine_due_entries WHERE subject_key=w.window_id)),
             (SELECT COUNT(*) FROM mail_notification_windows w
              JOIN engine_work_attempts a ON a.subject_key=w.window_id AND a.machine_kind='notice_window'
              JOIN engine_due_entries d ON d.subject_key=w.window_id AND d.work_kind='notice_window'
              WHERE w.recipient_actor=?2 AND a.state='retired' AND d.effective_due_ms IS NULL)",
        )
        .bind(stranded_member.to_string())
        .bind(matching_member.to_string())
        .fetch_one(&mut *new)
        .await
        .unwrap();
        assert_eq!(reached, (1, 1), "missing stranded or retired window");
        let mut reference = Vec::new();
        let mut actual = Vec::new();
        for target in [Some(&stranded_member), recipient] {
            reference.extend(original_statements(&workspace, &thread, target));
            actual.extend(cancellation_statements(&workspace, &thread, target));
        }
        assert_eq!(
            actual.len(),
            10,
            "two five-statement cancellations in one batch"
        );
        apply(old, &reference).await;
        remove_stranded_reference(old, stranded, stranded_attempt).await;
        if recipient == Some(&member)
            && let Some(first_window) = windows.first()
            && !first_window.due
            && first_window.items.is_empty()
        {
            remove_stranded_reference(old, 0, first_window.attempt).await;
        }
        apply(new, &actual).await;
        let orphans: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM engine_work_attempts a WHERE a.machine_kind='notice_window'
             AND NOT EXISTS (SELECT 1 FROM mail_notification_windows w WHERE w.window_id=a.subject_key)",
        )
        .fetch_one(&mut *new)
        .await
        .unwrap();
        assert_eq!(orphans, 0, "a failure outlived its window");
        assert_eq!(snapshot(new).await, snapshot(old).await);
        eprintln!(
            "checked member={} windows={} cancellations=2 stranded={stranded_attempt:?} retired=1",
            recipient.is_some(),
            windows.len()
        );
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Measurement {
    Member,
    Resolution,
    StrandedAttempt,
}

async fn measure_cancellation(others: i64, failures: i64, measurement: Measurement) -> u64 {
    let mut db = open_store().await;
    let target = match measurement {
        Measurement::StrandedAttempt => WindowSeed {
            due: false,
            attempt: Attempt::Retired,
            items: vec![],
        },
        Measurement::Member | Measurement::Resolution => WindowSeed {
            due: true,
            attempt: Attempt::Waiting,
            items: vec![(2, Some(10)), (2, Some(10))],
        },
    };
    seed(&mut db, &[target]).await;
    let windows = sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?1)
         INSERT INTO mail_notification_windows SELECT printf('019f0000-0000-7000-9000-%012x',i),printf('019f0000-0000-7000-9001-%012x',i),?2,?2,?2,?2 FROM n"
    ).bind(others).bind(STAMP).execute(&mut db).await.unwrap();
    let items = sqlx::query(
        "INSERT INTO mail_notification_window_items SELECT window_id,window_id,?1,?2,recipient_actor,created_at,updated_at FROM mail_notification_windows WHERE window_id LIKE '019f0000-%'"
    ).bind(key(2)).bind(key(11)).execute(&mut db).await.unwrap();
    assert_eq!(windows.rows_affected(), u64::try_from(others).unwrap());
    assert_eq!(items.rows_affected(), windows.rows_affected());
    let attempts = sqlx::query(
        "INSERT INTO engine_work_attempts
         SELECT window_id,'notice_window',window_id,'failing',1,due_at,'corrupt_row','due_at',created_at,updated_at,NULL,created_at,updated_at
         FROM mail_notification_windows WHERE window_id LIKE '019f0000-%' ORDER BY window_id LIMIT ?"
    ).bind(failures).execute(&mut db).await.unwrap();
    assert_eq!(attempts.rows_affected(), u64::try_from(failures).unwrap());
    let resolved = measurement == Measurement::Resolution;
    let actor = key(200).parse().unwrap();
    let statements = cancellation_statements(
        &key(2).parse().unwrap(),
        &key(10).parse().unwrap(),
        (!resolved).then_some(&actor),
    );
    assert_eq!(statements.len(), 5);
    // The ordinary member batch already clears its attempt before deleting items.
    // Measure the fourth statement on its own with a stranded record it must delete.
    let measured = if measurement == Measurement::StrandedAttempt {
        &statements[3..4]
    } else {
        &statements[..]
    };
    for guarded in measured {
        let statement = &guarded.statement;
        if statement.sql.starts_with("PRAGMA") {
            assert!(resolved);
            continue;
        }
        let mut query = sqlx::query(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {}",
            statement.sql
        )));
        for value in &statement.args {
            let SqlValue::Text(value) = value else {
                panic!("expected text")
            };
            query = query.bind(value.as_str());
        }
        let details: Vec<String> = query
            .fetch_all(&mut db)
            .await
            .unwrap()
            .iter()
            .map(|r| r.get("detail"))
            .collect();
        eprintln!(
            "{others} windows, {failures} failures: {} {details:?}",
            statement.sql
        );
        if measurement == Measurement::StrandedAttempt {
            assert!(details.iter().any(|line| {
                line.contains("central_work_attempts_subject (machine_kind=? AND subject_key=?)")
            }));
        }
        // Resolution scans only the distinct windows found by the thread index.
        assert!(
            details
                .iter()
                .all(|line| !line.starts_with("SCAN ") || (resolved && line == "SCAN w"))
        );
        if statement
            .sql
            .starts_with("DELETE FROM mail_notification_window_items")
            || resolved
        {
            assert!(
                details
                    .iter()
                    .any(|line| line.contains("notification_window_items_by_thread"))
            );
        } else {
            assert!(
                details
                    .iter()
                    .any(|line| line.contains("notification_windows_open"))
            );
        }
    }
    let steps = Arc::new(AtomicU64::new(0));
    let counted = Arc::clone(&steps);
    db.lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counted.fetch_add(1, Ordering::Relaxed);
            true
        });
    apply(&mut db, measured).await;
    db.lock_handle().await.unwrap().remove_progress_handler();
    let remaining: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM mail_notification_windows),
                (SELECT COUNT(*) FROM mail_notification_window_items),
                (SELECT COUNT(*) FROM engine_due_entries),
                (SELECT COUNT(*) FROM engine_work_attempts)",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    let owner_left = i64::from(measurement == Measurement::StrandedAttempt);
    assert_eq!(remaining, (others + owner_left, others, 0, failures));
    let target_records: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='notice_window' AND subject_key=?"
    ).bind(key(100)).fetch_one(&mut db).await.unwrap();
    assert_eq!(target_records, 0);
    steps.load(Ordering::Relaxed)
}

#[tokio::test]
async fn cancellation_work_is_bounded_by_the_target_not_other_open_windows() {
    for measurement in [Measurement::Member, Measurement::Resolution] {
        let small = measure_cancellation(100, 0, measurement).await;
        let large = measure_cancellation(5000, 0, measurement).await;
        eprintln!("{measurement:?} cancellation VM steps 100={small} 5000={large}");
        assert!(small > 0 && large > 0 && large < 2 * small);
    }
    let small = measure_cancellation(100, 100, Measurement::StrandedAttempt).await;
    let more_windows = measure_cancellation(5000, 100, Measurement::StrandedAttempt).await;
    let more_failures = measure_cancellation(5000, 5000, Measurement::StrandedAttempt).await;
    eprintln!(
        "stranded attempt VM steps (windows/failures) 100/100={small} 5000/100={more_windows} 5000/5000={more_failures}"
    );
    assert!(small > 0);
    assert_eq!(more_windows, small);
    assert_eq!(more_failures, more_windows);
}
