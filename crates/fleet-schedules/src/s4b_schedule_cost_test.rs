use super::store;
use crate::{s4b_instructions as library, s4b_schedule_reconnect as wake};
use sqlx::Row;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn statement_cost(rows: i64) -> Vec<usize> {
    let mut db = store().await;
    sqlx::query("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?1)
 INSERT INTO automation_instructions(instruction_id,name,creator_json,created_by_key,current_revision,created_at,updated_at)
 SELECT printf('019f0000-0000-7000-8006-%012d',n),'check','{}','other',1,'2026-12-02T10:00:00.000Z','2026-12-02T10:00:00.000Z' FROM ids").bind(rows).execute(&mut db).await.unwrap();
    sqlx::query("INSERT INTO automation_instruction_revisions (revision_id,instruction_id,revision,body,author_json,created_at,updated_at)
 SELECT replace(instruction_id,'8006','8007'),instruction_id,1,'text','{}',created_at,updated_at FROM automation_instructions").execute(&mut db).await.unwrap();
    sqlx::query("INSERT INTO automation_schedules(automation_id,target,timing_rule,anchor_at,expires_at,text,state,created_at,updated_at,schedule_kind,target_machine_id,target_session_id,ownership,run_timeout_seconds,created_by_json,created_by_key,ends_at_json,catch_up_on_reconnect,instruction_template_id)
 SELECT replace(instruction_id,'8006','8008'),'{}','{}',created_at,updated_at,'text','active',created_at,updated_at,'s4b','other','other','existingSession',60,'{}','other','{}',1,instruction_id FROM automation_instructions").execute(&mut db).await.unwrap();
    sqlx::query("INSERT INTO automation_schedule_runs(run_id,schedule_id,instruction_text,target_machine_id,target_session_id,effective_timeout_seconds,due_at,retry_count,state,state_json,created_at,updated_at)
 SELECT replace(automation_id,'8008','8009'),automation_id,'text','other','other',60,created_at,0,'due','{}',created_at,updated_at FROM automation_schedules").execute(&mut db).await.unwrap();
    let id = "019f0000-0000-7000-8006-000000000001";

    use crate::s4b_schedule_writes as writes;
    let ts = "2026-12-02T10:00:00.000Z";
    let schedule = "019f0000-0000-7000-8008-000000000001";
    let run = "019f0000-0000-7000-8009-000000000001";
    let new_id = "019f0000-0000-7000-8011-000000000001";
    let new_schedule = "019f0000-0000-7000-8011-000000000002";
    let mut counts = Vec::new();
    for (statement, params) in [
        (crate::s4b_fresh_launch::ANCHOR, vec![id]),
        (wake::LOCAL, vec!["missing", ""]),
        (wake::ATTACHED, vec!["missing", ""]),
        (wake::LATEST, vec!["019f0000-0000-7000-8008-000000000001"]),
        (library::READ_BODY, vec![id, "1"]),
        (
            library::VISIBLE,
            vec![id, "creator", "machine", "session", "central"],
        ),
        (library::LIST, vec!["", "11"]),
        (library::LIST, vec![id, "11"]),
        (
            library::LIST_VISIBLE,
            vec!["creator", "machine", "session", "central", "", "11"],
        ),
        (
            library::LIST_VISIBLE,
            vec!["creator", "machine", "session", "central", id, "11"],
        ),
        (library::REVISIONS, vec![id, "0", "11"]),
        (crate::s4b_portable_jsonl::HISTORY, vec![id]),
        (
            writes::CREATE_TEMPLATE,
            vec![new_id, "check", "{}", "creator", "1", ts],
        ),
        (writes::ADVANCE_TEMPLATE, vec!["2", ts, new_id, "1"]),
        (
            writes::APPEND_REVISION,
            vec![
                "019f0000-0000-7000-8011-000000000003",
                new_id,
                "2",
                "revised",
                "{}",
                ts,
            ],
        ),
        (
            writes::CREATE_SCHEDULE,
            vec![
                new_schedule,
                "{}",
                "{}",
                ts,
                ts,
                ts,
                "body",
                ts,
                "active",
                ts,
                ts,
                "machine",
                "target",
                "central",
                "existingSession",
                "60",
                "{}",
                "creator",
                "{}",
                "fresh_session_per_run",
                "1",
                r#"{"endpointId":"claude-local"}"#,
                new_id,
                "1",
            ],
        ),
        (
            writes::EDIT_SCHEDULE,
            vec![
                "updated",
                "60",
                "active",
                ts,
                ts,
                ts,
                new_schedule,
                ts,
                "body",
                "60",
                "active",
                ts,
                ts,
                "{}",
                ts,
                ts,
                "{}",
                "{}",
                ts,
                "{}",
                new_id,
                "2",
            ],
        ),
        (
            writes::RECORD_RUN,
            vec![
                "019f0000-0000-7000-8011-000000000004",
                schedule,
                "frozen",
                "other",
                "other",
                "central",
                "machine",
                "session",
                "enrollment",
                "1",
                "60",
                ts,
                "0",
                "due",
                "{}",
                ts,
                ts,
            ],
        ),
        (
            writes::SETTLE_RUN,
            vec![
                "0",
                "finished",
                "{}",
                "machine",
                "session",
                "enrollment",
                "1",
                "child",
                "done",
                ts,
                run,
                "{}",
                ts,
            ],
        ),
    ] {
        let writing = statement.starts_with("INSERT") || statement.starts_with("UPDATE");
        let mut plan = sqlx::query(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {statement}"
        )));
        let mut query = sqlx::query(statement);
        for value in params {
            plan = plan.bind(value);
            query = query.bind(value);
        }
        let details = plan
            .fetch_all(&mut db)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect::<Vec<_>>();
        if writing {
            assert!(
                !details.iter().any(|line| line.contains("SCAN ")),
                "{details:?}"
            );
        }
        let count = Arc::new(AtomicUsize::new(0));
        let counter = count.clone();
        db.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        let returned = if writing {
            let result = query.execute(&mut db).await.unwrap();
            assert_eq!(result.rows_affected(), 1, "{statement}");
            1
        } else {
            query.fetch_all(&mut db).await.unwrap().len()
        };
        db.lock_handle().await.unwrap().remove_progress_handler();
        let steps = count.load(Ordering::Relaxed);
        eprintln!(
            "rows={rows} steps={steps} result_count={returned} sql={statement} plan={details:?}"
        );
        counts.push(steps);
    }
    counts
}
#[tokio::test]
async fn unrelated_schedule_and_template_history_does_not_increase_lookup_work() {
    let small = statement_cost(100).await;
    let large = statement_cost(5000).await;
    for (before, after) in small.into_iter().zip(large) {
        assert!(
            before > 0 && after > 0 && after < 2 * before,
            "{before} -> {after}"
        );
    }
}
