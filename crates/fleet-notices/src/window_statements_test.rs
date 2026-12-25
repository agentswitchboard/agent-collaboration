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
use workspace_model::{ThreadId, WorkspaceId};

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

struct WindowSeed {
    due: bool,
    failed: bool,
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
                "INSERT INTO engine_due_entries VALUES (?1,'notice_window','item',?2,1,1,1,?3,?3)",
            )
            .bind(key(300 + n))
            .bind(&id)
            .bind(STAMP)
            .execute(&mut *db)
            .await
            .unwrap();
        }
        if window.failed {
            sqlx::query("INSERT INTO engine_work_attempts VALUES (?1,'notice_window',?2,'failing',2,?3,'corrupt_row','due_at',?3,?3,NULL,?3,?3)")
                .bind(key(400+n)).bind(&id).bind(STAMP).execute(&mut *db).await.unwrap();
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

#[hegel::test(test_cases = 48)]
fn cancellation_matches_the_old_rows_except_for_an_empty_unscheduled_member_window(
    case: hegel::TestCase,
) {
    let draw = |max| case.draw(gs::integers::<u32>().min_value(0).max_value(max));
    let mut windows: Vec<_> = (0..=draw(7))
        .map(|_| WindowSeed {
            due: case.draw(gs::booleans()),
            failed: case.draw(gs::booleans()),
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
    // Every draw includes a matching window and one the cancellation must leave alone.
    // The first, randomly damaged window remains a separate member target.
    let matching_member = key(200 + u32::try_from(windows.len()).unwrap())
        .parse()
        .unwrap();
    windows.push(WindowSeed {
        due: true,
        failed: true,
        items: vec![(2, Some(10))],
    });
    windows.push(WindowSeed {
        due: true,
        failed: true,
        items: vec![(3, Some(10)), (2, None)],
    });
    let workspace = key(2).parse().unwrap();
    let thread = key(10).parse().unwrap();
    let member = key(200).parse().unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            for recipient in [Some(&member), Some(&matching_member), None] {
                let mut old = open_store().await;
                let mut new = open_store().await;
                seed(&mut old, &windows).await;
                seed(&mut new, &windows).await;
                apply(
                    &mut old,
                    &original_statements(&workspace, &thread, recipient),
                )
                .await;
                let remove_stranded =
                    recipient == Some(&member) && !windows[0].due && windows[0].items.is_empty();
                if remove_stranded {
                    let removed =
                        sqlx::query("DELETE FROM mail_notification_windows WHERE window_id=?")
                            .bind(key(100))
                            .execute(&mut old)
                            .await
                            .unwrap();
                    assert_eq!(removed.rows_affected(), 1);
                }
                apply(
                    &mut new,
                    &cancellation_statements(&workspace, &thread, recipient),
                )
                .await;
                assert_eq!(snapshot(&mut new).await, snapshot(&mut old).await);
                eprintln!(
                    "checked member={} windows={} stranded={remove_stranded}",
                    recipient.is_some(),
                    windows.len()
                );
            }
        });
}

async fn measure_cancellation(others: i64, resolved: bool) -> u64 {
    let mut db = open_store().await;
    let target = WindowSeed {
        due: true,
        failed: true,
        items: vec![(2, Some(10)), (2, Some(10))],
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
    let actor = key(200).parse().unwrap();
    let statements = cancellation_statements(
        &key(2).parse().unwrap(),
        &key(10).parse().unwrap(),
        (!resolved).then_some(&actor),
    );
    assert_eq!(statements.len(), if resolved { 5 } else { 4 });
    for guarded in &statements {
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
        eprintln!("{others} windows: {} {details:?}", statement.sql);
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
    apply(&mut db, &statements).await;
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
    assert_eq!(remaining, (others, others, 0, 0));
    steps.load(Ordering::Relaxed)
}

#[tokio::test]
async fn cancellation_work_is_bounded_by_the_target_not_other_open_windows() {
    for resolved in [false, true] {
        let small = measure_cancellation(100, resolved).await;
        let large = measure_cancellation(5000, resolved).await;
        eprintln!("resolved={resolved} cancellation VM steps 100={small} 5000={large}");
        assert!(small > 0 && large > 0 && large < 2 * small);
    }
}
