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
    snapshots: Option<&[(String, String)]>,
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
    for row in &detail {
        eprintln!(
            "{name} {size} EQP {} {} {} {}",
            row.get::<i64, _>(0),
            row.get::<i64, _>(1),
            row.get::<i64, _>(2),
            row.get::<String, _>(3)
        );
    }
    if snapshots.is_some() {
        let plan: Vec<_> = detail.iter().map(|row| row.get::<&str, _>(3)).collect();
        assert!(
            plan.iter().all(|step| !step.starts_with("SCAN ")),
            "{name}: {plan:?}"
        );
        assert!(
            plan.iter().any(|step| step.starts_with("SEARCH s ")
                && step.contains("idx_machine_harness_snapshots_org_owner")),
            "{name}: {plan:?}"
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
    if let Some(expected) = snapshots {
        let actual: Vec<(String, String)> = rows
            .iter()
            .map(|row| (row.get("machine_id"), row.get("harness")))
            .collect();
        assert_eq!(actual, expected, "{name}");
    } else if sql.starts_with("SELECT") {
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
    // Exercise both sides of the caller's machine (019f...) so an early hit
    // cannot hide a walk of earlier history or a scan beyond the cursor.
    let ids = format!(
        "CREATE TEMP TABLE ids AS WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<{size})
         SELECT printf('%s0000-0000-7000-8000-%012x', CASE WHEN x%2=1 THEN '018f' ELSE '01af' END, (x+1)/2) AS id FROM n;"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("{ids}
      INSERT INTO login_machines(machine_id,label,state,enrollment_generation,created_at,updated_at) SELECT id,'Mac','enrolled',1,'t','t' FROM ids;
      INSERT INTO login_machine_approvals(approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,created_at,updated_at) SELECT id,id,id,'Mac','[]','enrolled',id,'allow',0,'t','t','t' FROM ids;
      INSERT INTO login_machine_allowances(allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at) SELECT id,id,'{}','withdrawn',id,'test','t','t' FROM ids;
      INSERT INTO machine_handoff_keys SELECT id,'{}',id,id,'k','p','t','t' FROM ids;
      INSERT INTO machine_harness_snapshots SELECT id,'{}',id,id,id,'codex',id,1,1,'{{}}','t','t' FROM ids;
      INSERT INTO machine_onboarding_ceremonies(ceremony_id,organization_id,machine_id,enrollment_id,owner_person_id,harness,method,profile_label,state,expires_at_ms,created_at,updated_at,router_run_id) SELECT id,'{}',id,id,id,'codex','setup_token','x','pending_challenge',1,'t','t',id FROM ids;",id(6),id(1),id(1),id(1)))).execute(&mut c).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!("{ids}
      INSERT INTO workspace_extension_bundles SELECT id,id,1,'digest','{{}}',id,'t','t' FROM ids;
      INSERT INTO workspace_extension_projections(projection_id,workspace_id,machine_id,harness,target_revision,state,created_at,updated_at) SELECT id,id,id,'codex',1,'projected','t','t' FROM ids;"))).execute(&mut w).await.unwrap();
    let mut counts = BTreeMap::new();
    macro_rules! check {
        ($db:ident,$name:literal,$sql:expr,$args:tt) => {{
            let values = json!($args);
            counts.insert(
                $name,
                measured(
                    &mut $db,
                    $name,
                    $sql,
                    values.as_array().unwrap(),
                    size,
                    None,
                )
                .await,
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
        [id(1), "", "", id(5), "", 11]
    );
    check!(
        c,
        "cursor",
        central!("page_snapshots"),
        [id(1), id(1), "codex", id(5), "", 11]
    );
    check!(
        c,
        "usage-first",
        central!("page_workspace_usage"),
        [id(1), "", "", id(5), id(6), 11]
    );
    check!(
        c,
        "usage-cursor",
        central!("page_workspace_usage"),
        [id(1), id(1), "codex", id(5), id(6), 11]
    );
    // Other workspaces in the same organization can have many active Macs.
    // A machine-first index must not hide a linear walk of their allowances.
    sqlx::query("INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES (?,'Elsewhere','active','t','t')").bind(id(7)).execute(&mut c).await.unwrap();
    sqlx::query("UPDATE login_machine_allowances SET state='active', workspace_id=? WHERE state='withdrawn'").bind(id(7)).execute(&mut c).await.unwrap();
    check!(
        c,
        "usage-other-workspaces",
        central!("page_workspace_usage"),
        [id(1), "", "", id(5), id(6), 11]
    );
    check!(
        c,
        "usage-other-workspaces-cursor",
        central!("page_workspace_usage"),
        [
            id(1),
            "017f0000-0000-7000-8000-000000000001",
            "codex",
            id(5),
            id(6),
            11
        ]
    );
    // Even when every unrelated Mac is allowed in this workspace, its
    // snapshots belong only to the enrolled owner.
    sqlx::query("UPDATE login_machine_allowances SET workspace_id=? WHERE workspace_id=?")
        .bind(id(6))
        .bind(id(7))
        .execute(&mut c)
        .await
        .unwrap();
    check!(
        c,
        "usage-same-workspace",
        central!("page_workspace_usage"),
        [id(1), "", "", id(5), id(6), 11]
    );
    check!(
        c,
        "usage-same-workspace-cursor",
        central!("page_workspace_usage"),
        [id(1), id(1), "codex", id(5), id(6), 11]
    );
    check!(
        c,
        "publish-second-harness",
        central!("publish_snapshot"),
        [
            id(46),
            id(1),
            id(2),
            id(3),
            id(4),
            "claude",
            id(5),
            1,
            1,
            "{}",
            "t"
        ]
    );
    measure_owner_pages(&mut c, size, &mut counts).await;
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
            "t",
            id(7)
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
    sqlx::query(
        "UPDATE machine_onboarding_ceremonies SET state='envelope_relayed' WHERE ceremony_id=?",
    )
    .bind(id(43))
    .execute(&mut c)
    .await
    .unwrap();
    check!(
        c,
        "interrupt",
        central!("interrupt_ceremonies"),
        ["t", id(1), id(2), id(8)]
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

async fn measure_owner_pages(
    db: &mut SqliteConnection,
    size: usize,
    counts: &mut BTreeMap<&'static str, usize>,
) {
    let own = [(id(2), "claude".to_owned()), (id(2), "codex".to_owned())];
    // Admin authority does not widen snapshot visibility. Give the admin
    // their own enrolled Mac so both cursor pages must return a real row.
    sqlx::query("INSERT INTO login_machines(machine_id,label,state,enrollment_generation,created_at,updated_at) VALUES (?,'Mac','enrolled',1,'t','t')")
        .bind(id(90)).execute(&mut *db).await.unwrap();
    sqlx::query("INSERT INTO login_machine_approvals(approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,created_at,updated_at) VALUES (?,?,?,'Mac','[]','enrolled',?,'allow',0,'t','t','t')")
        .bind(id(91)).bind(id(92)).bind(id(90)).bind(id(9)).execute(&mut *db).await.unwrap();
    for (key, harness) in [(93, "claude"), (94, "codex")] {
        sqlx::query(central!("publish_snapshot"))
            .bind(id(key))
            .bind(id(1))
            .bind(id(90))
            .bind(id(91))
            .bind(id(95))
            .bind(harness)
            .bind(id(9))
            .bind(1)
            .bind(1)
            .bind("{}")
            .bind("t")
            .execute(&mut *db)
            .await
            .unwrap();
    }
    let admin = [(id(90), "claude".to_owned()), (id(90), "codex".to_owned())];
    for (person, machine, expected, names) in [
        (
            5,
            2,
            own,
            [
                "member-first",
                "member-cursor",
                "member-named-first",
                "member-named-cursor",
            ],
        ),
        (
            9,
            90,
            admin,
            [
                "admin-first",
                "admin-cursor",
                "admin-named-first",
                "admin-named-cursor",
            ],
        ),
    ] {
        for (offset, after, harness) in [(0, String::new(), ""), (1, id(machine), "claude")] {
            for (name, sql, args) in [
                (
                    names[offset],
                    central!("page_snapshots"),
                    json!([id(1), after, harness, id(person), "", 11]),
                ),
                (
                    names[2 + offset],
                    central!("page_snapshots_by_machine"),
                    json!([id(1), after, harness, id(person), id(machine), "", 11]),
                ),
            ] {
                counts.insert(
                    name,
                    measured(
                        db,
                        name,
                        sql,
                        args.as_array().unwrap(),
                        size,
                        Some(&expected[offset..]),
                    )
                    .await,
                );
            }
        }
    }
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
