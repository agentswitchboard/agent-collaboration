//! Run the production statement texts, exhausting each cursor under a SQLite VM meter.
use super::*;
use sqlx::{Connection, Row, SqliteConnection};
use std::collections::BTreeMap;
macro_rules! central {
    ($name:literal) => {
        include_str!(concat!(
            "../../../../collaboration-central-core/src/harness_accounts/queries/",
            $name,
            ".sql"
        ))
    };
}
macro_rules! workspace {
    ($name:literal) => {
        include_str!(concat!(
            "../../../../fleet-workspace-service/src/queries/",
            $name,
            ".sql"
        ))
    };
}

async fn measured(
    db: &mut SqliteConnection,
    name: &str,
    sql: &'static str,
    args: &[Value],
    size: usize,
) -> usize {
    let mut plan = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")));
    let mut run = sqlx::query(sql);
    for arg in args {
        if let Some(n) = arg.as_i64() {
            plan = plan.bind(n);
            run = run.bind(n)
        } else {
            plan = plan.bind(arg.as_str().map(str::to_owned));
            run = run.bind(arg.as_str().map(str::to_owned));
        }
    }
    let detail = plan.fetch_all(&mut *db).await.unwrap();
    if detail.is_empty() {
        eprintln!("{name} {size} EQP [] (VALUES write)")
    }
    for row in detail {
        eprintln!(
            "{name} {size} EQP {} {} {} {}",
            row.get::<i64, _>(0),
            row.get::<i64, _>(1),
            row.get::<i64, _>(2),
            row.get::<String, _>(3)
        );
    }
    let count = Arc::new(AtomicUsize::new(0));
    let meter = count.clone();
    db.lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            meter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let rows = run.fetch_all(&mut *db).await.unwrap();
    db.lock_handle().await.unwrap().remove_progress_handler();
    let count = count.load(Ordering::Relaxed);
    eprintln!("{name} {size} rows={} instructions={count}", rows.len());
    if sql.starts_with("SELECT") {
        assert_eq!(rows.len(), usize::from(!name.ends_with("miss")), "{name}")
    } else {
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT changes()")
                .fetch_one(db)
                .await
                .unwrap(),
            1,
            "{name}"
        )
    }
    count
}

async fn measure(size: usize) -> BTreeMap<&'static str, usize> {
    let f = Fixture::new().await;
    let mut c = f.db("central").await;
    let mut w = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    workspace_migrator().run(&mut w).await.unwrap();
    let ids = format!(
        "CREATE TEMP TABLE ids AS WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<{size}) SELECT printf('018f0000-0000-7000-8000-%012x',x) AS id FROM n;"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("{ids}
      INSERT INTO login_machines(machine_id,label,state,enrollment_generation,created_at,updated_at) SELECT id,'Mac','enrolled',1,'t','t' FROM ids;
      INSERT INTO login_machine_approvals(approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,created_at,updated_at) SELECT id,id,id,'Mac','[]','enrolled',id,'allow',0,'t','t','t' FROM ids;
      INSERT INTO login_machine_allowances(allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) SELECT id,id,'{}','withdrawn',id,'test','t','t' FROM ids;
      INSERT INTO machine_handoff_keys SELECT id,'{}',id,id,'k','p','t','t' FROM ids;
      INSERT INTO machine_harness_snapshots SELECT id,'{}',id,id,id,'codex','personal:'||id,id,1,1,'{{}}','t','t' FROM ids;
      INSERT INTO machine_onboarding_ceremonies(ceremony_id,organization_id,machine_id,enrollment_id,owner_person_id,harness,method,profile_label,state,expires_at_ms,created_at,updated_at) SELECT id,'{}',id,id,id,'codex','setup_token','x','pending_challenge',1,'t','t' FROM ids;",id(6),id(1),id(1),id(1)))).execute(&mut c).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("{ids}
      INSERT INTO workspace_extension_bundles SELECT id,id,1,'digest','{{}}',id,'t','t' FROM ids;
      INSERT INTO workspace_extension_projections(projection_id,workspace_id,machine_id,harness,target_revision,state,created_at,updated_at) SELECT id,id,id,'codex',1,'projected','t','t' FROM ids;"))).execute(&mut w).await.unwrap();
    let mut counts = BTreeMap::new();
    macro_rules! check {
        ($db:ident,$name:literal,$sql:expr,$args:tt) => {{
            let values = json!($args);
            counts.insert(
                $name,
                measured(&mut $db, $name, $sql, values.as_array().unwrap(), size).await,
            );
        }};
    }
    check!(c, "enrollment", central!("active_enrollment"), [id(2)]);
    check!(
        c,
        "enrollment-miss",
        central!("active_enrollment"),
        [id(44)]
    );
    check!(c, "workspace", central!("workspace_state"), [id(6)]);
    check!(c, "allowed", central!("machine_allowance"), [id(2), id(6)]);
    check!(
        c,
        "register",
        central!("register_key"),
        [id(41), id(1), id(2), id(3), "k", "pk", "t"]
    );
    check!(c, "key", central!("read_key"), [id(1), id(2), id(3)]);
    check!(c, "key-miss", central!("read_key"), [id(1), id(2), id(44)]);
    let scope = format!("personal:{}", id(5));
    check!(
        c,
        "publish",
        central!("publish_snapshot"),
        [
            id(42),
            id(1),
            id(2),
            id(3),
            id(4),
            "codex",
            scope,
            id(5),
            1,
            1,
            "{}",
            "t"
        ]
    );
    check!(
        c,
        "first",
        central!("page_snapshots"),
        [id(1), "", "", "", "", "", id(5), 0, 11]
    );
    check!(
        c,
        "cursor",
        central!("page_snapshots"),
        [id(1), id(1), "codex", scope, "", "", id(5), 0, 11]
    );
    check!(
        c,
        "usage-first",
        central!("page_workspace_usage"),
        [id(1), "", "", "", id(6), id(5), 11]
    );
    check!(
        c,
        "usage-cursor",
        central!("page_workspace_usage"),
        [id(1), id(1), "codex", scope, id(6), id(5), 11]
    );
    // Other workspaces in the same organization can have many active Macs.
    // A machine-first index must not hide a linear walk of their allowances.
    sqlx::query("INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES (?,'Elsewhere','active','t','t')").bind(id(7)).execute(&mut c).await.unwrap();
    sqlx::query("UPDATE login_machine_allowances SET state='active', workspace_id=? WHERE state='withdrawn'").bind(id(7)).execute(&mut c).await.unwrap();
    sqlx::query("UPDATE machine_harness_snapshots SET owner_person_id=NULL,scope_key='org_commercial:'||organization_id WHERE machine_id<>?").bind(id(2)).execute(&mut c).await.unwrap();
    check!(
        c,
        "usage-other-workspaces",
        central!("page_workspace_usage"),
        [id(1), "", "", "", id(6), id(5), 11]
    );
    check!(
        c,
        "usage-other-workspaces-cursor",
        central!("page_workspace_usage"),
        [
            id(1),
            "017f0000-0000-7000-8000-000000000001",
            "codex",
            scope,
            id(6),
            id(5),
            11
        ]
    );
    check!(
        c,
        "begin",
        central!("begin_ceremony"),
        [
            id(43),
            id(1),
            id(2),
            id(3),
            id(5),
            "codex",
            "setup_token",
            null,
            "x",
            100,
            "t"
        ]
    );
    check!(c, "ceremony", central!("read_ceremony"), [id(43), id(1)]);
    check!(
        c,
        "transition",
        central!("move_ceremony"),
        [
            "challenge_ready",
            "{}",
            null,
            "t",
            id(43),
            id(1),
            id(3),
            "pending_challenge"
        ]
    );
    check!(
        c,
        "expire",
        central!("expire_ceremonies"),
        ["t", id(1), id(2), "codex", 100]
    );
    check!(
        w,
        "bundle-write",
        workspace!("upsert_extension_bundle"),
        [id(44), id(6), 1, "k", "{}", id(5), "t"]
    );
    check!(
        w,
        "bundle-read",
        workspace!("read_extension_bundle"),
        [id(6)]
    );
    check!(
        w,
        "start",
        workspace!("start_extension_projection"),
        [id(45), id(6), id(2), "codex", 1, "t"]
    );
    check!(
        w,
        "failure",
        workspace!("fail_extension_projection"),
        [id(6), id(2), "codex", 1, "t"]
    );
    check!(
        w,
        "report",
        workspace!("report_extension_projection"),
        [id(6), id(2), "codex", 1, 1, "k", "projected", null, "t"]
    );
    check!(
        w,
        "drift",
        workspace!("drift_extension_projections"),
        [id(6), "t"]
    );
    check!(
        w,
        "projection-first",
        workspace!("page_extension_projections"),
        [id(6), "", "", 11]
    );
    check!(
        w,
        "projection-cursor",
        workspace!("page_extension_projections"),
        [id(6), id(1), "codex", 11]
    );
    check!(
        w,
        "machine-first",
        workspace!("machine_extension_projections"),
        [id(6), id(2), "", 11]
    );
    check!(
        w,
        "machine-cursor",
        workspace!("machine_extension_projections"),
        [id(6), id(2), "claude", 11]
    );
    f.close().await;
    counts
}

#[tokio::test]
async fn sqlite_cost_01_unrelated_rows() {
    let small = measure(100).await;
    let large = measure(5000).await;
    let mut failures = Vec::new();
    for (name, n) in small {
        let m = large[name];
        eprintln!("P23 {name} {n} {m}");
        if n == 0 || m == 0 || m >= 2 * n {
            failures.push(name)
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
