//! SQLITE-COST-01: exercise successful lookups and both stores' deletion writes.
use super::{
    ABSENT, Bind, CHILD, ENROLLMENT, MACHINE, OTHER_MAC, PARENT, REGISTERED, Text, WORKSPACE,
    bound, seeded_store,
};
use sqlx::{Connection, Row, SqliteConnection};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const NOTICE: &str =
    include_str!("../../../collaboration-central-core/src/queries/ephemeral_notice_recipient.sql");
const ATTACHED: &str = include_str!("../../../fleet-schedules/src/queries/reconnect_attached.sql");
const READ: &str =
    include_str!("../../../collaboration-central-core/src/queries/read_work_log_text.sql");
const CLEAR: &str =
    include_str!("../../../collaboration-central-core/src/queries/clear_work_log_text.sql");
const SCRUB: &str =
    include_str!("../../../collaboration-central-core/src/queries/scrub_decision_proposal.sql");

async fn measure(
    db: &mut SqliteConnection,
    rows: i64,
    sql: &'static str,
    args: &[Bind],
    indexes: &[&str],
    hit: bool,
) -> usize {
    let plan = bound(&format!("EXPLAIN QUERY PLAN {sql}"), args)
        .fetch_all(&mut *db)
        .await
        .unwrap();
    eprintln!("history={rows} hit={hit} sql={sql}");
    for step in &plan {
        let detail = step.get::<&str, _>("detail");
        eprintln!(
            "{} parent={} {detail}",
            step.get::<i64, _>("id"),
            step.get::<i64, _>("parent")
        );
        assert!(!detail.starts_with("SCAN "), "{detail}");
        if detail.contains("TEMP B-TREE") {
            assert_eq!(sql, ATTACHED);
            assert!(detail.contains("ORDER BY"));
        }
    }
    for index in indexes {
        assert!(
            plan.iter().any(|row| {
                let detail = row.get::<&str, _>("detail");
                detail.starts_with("SEARCH ") && detail.contains(index)
            }),
            "missing seek on {index}"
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
    let query = bound(sql, args);
    if sql.starts_with("UPDATE") {
        assert_eq!(
            query.execute(&mut *db).await.unwrap().rows_affected(),
            u64::from(hit)
        );
    } else {
        let result = query.fetch_all(&mut *db).await.unwrap();
        assert_eq!(result.len(), usize::from(hit));
        if hit && sql == ATTACHED {
            assert_eq!(result[0].get::<&str, _>("automation_id"), PARENT);
        }
        if hit && sql == READ {
            assert_eq!(result[0].get::<&str, _>("body"), "entry");
        }
    }
    db.lock_handle().await.unwrap().remove_progress_handler();
    let steps = count.load(Ordering::Relaxed);
    eprintln!("rows={rows} steps={steps}");
    assert!(steps > 0);
    steps
}

async fn costs(rows: i64) -> Vec<usize> {
    let mut central = seeded_store(rows, OTHER_MAC).await;
    sqlx::query("UPDATE actor_machine_sessions SET is_ephemeral=1 WHERE central_session_id=?")
        .bind(CHILD)
        .execute(&mut central)
        .await
        .unwrap();
    sqlx::query("INSERT INTO login_machines(machine_id,label,state,created_at,updated_at) VALUES (?1,'Mac','enrolled',?2,?2)")
        .bind(MACHINE).bind(REGISTERED).execute(&mut central).await.unwrap();
    sqlx::query("INSERT INTO login_machine_approvals(approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,created_at,updated_at)
        VALUES (?1,?1,?2,'Mac','[]','enrolled',?3,'machine:approve',1,?4,?4,?4)")
        .bind(ENROLLMENT).bind(MACHINE).bind(PARENT).bind(REGISTERED).execute(&mut central).await.unwrap();
    sqlx::query("INSERT INTO automation_schedules(automation_id,target,timing_rule,anchor_at,expires_at,text,state,created_at,updated_at,schedule_kind,target_central_session_id,catch_up_on_reconnect)
        SELECT central_session_id,'{}','{}',created_at,updated_at,'instruction','active',created_at,updated_at,'s4b',central_session_id,1
        FROM actor_machine_sessions WHERE (current_machine_id=?1 AND session_state='active') OR central_session_id=?2")
        .bind(OTHER_MAC).bind(PARENT).execute(&mut central).await.unwrap();
    sqlx::query("INSERT INTO approval_owner_decision_proposals(entry_id,request_id,proposer_session_id,workspace_id,draft_json,created_at,updated_at)
        SELECT central_session_id,central_session_id,central_session_id,workspace_id,json_object('body','entry'),created_at,updated_at FROM actor_machine_sessions WHERE (current_machine_id=?1 AND session_state='active') OR central_session_id=?2")
        .bind(OTHER_MAC).bind(PARENT).execute(&mut central).await.unwrap();
    let mut workspace = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    crate::workspace_migrations::workspace_migrator()
        .run(&mut workspace)
        .await
        .unwrap();
    sqlx::query("INSERT INTO workspace_areas(area_id,name,description,state,created_at,updated_at) VALUES(?1,'area','','active',?2,?2)")
        .bind(ENROLLMENT).bind(REGISTERED).execute(&mut workspace).await.unwrap();
    sqlx::query("INSERT INTO workspace_projects(project_id,area_id,title,description,status,created_at,updated_at) VALUES(?1,?2,'project','','active',?3,?3)")
        .bind(WORKSPACE).bind(ENROLLMENT).bind(REGISTERED).execute(&mut workspace).await.unwrap();
    sqlx::query("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?1)
        INSERT INTO workspace_work_log_entries(entry_id,project_id,author,body,category,status,created_at,updated_at,created_position)
        SELECT printf('019f0000-0000-7000-8000-%012d',n),?2,'author','entry','log','active',?3,?3,n FROM ids
        UNION ALL SELECT ?4,?2,'author','entry','log','active',?3,?3,?1+1")
        .bind(rows).bind(WORKSPACE).bind(REGISTERED).bind(PARENT).execute(&mut workspace).await.unwrap();
    let mut counts = Vec::new();
    for hit in [false, true] {
        let entry = if hit { PARENT } else { ABSENT };
        counts.extend([
            measure(
                &mut central,
                rows,
                NOTICE,
                &[Text(MACHINE), Text(if hit { CHILD } else { ABSENT })],
                &["actor_machine_sessions_current_address"],
                hit,
            )
            .await,
            measure(
                &mut central,
                rows,
                ATTACHED,
                &[Text(MACHINE), Text(if hit { "" } else { PARENT })],
                &[
                    "machine_approvals_enrolled",
                    "actor_machine_sessions_active_by_enrollment",
                    "s4b_catch_up_by_anchor",
                ],
                hit,
            )
            .await,
            measure(
                &mut workspace,
                rows,
                READ,
                &[Text(entry)],
                &["sqlite_autoindex_workspace_work_log_entries_1"],
                hit,
            )
            .await,
            measure(
                &mut workspace,
                rows,
                CLEAR,
                &[Text(REGISTERED), Text(CHILD), Text(entry)],
                &["sqlite_autoindex_workspace_work_log_entries_1"],
                hit,
            )
            .await,
            measure(
                &mut central,
                rows,
                SCRUB,
                &[Text(REGISTERED), Text(entry), Text(WORKSPACE)],
                &["sqlite_autoindex_approval_owner_decision_proposals_1"],
                hit,
            )
            .await,
        ]);
    }
    counts
}

#[tokio::test]
async fn notice_attached_reconnect_and_work_log_deletion_seek_bounded_rows() {
    let small = costs(100).await;
    let large = costs(5000).await;
    assert_eq!(small, large);
}
