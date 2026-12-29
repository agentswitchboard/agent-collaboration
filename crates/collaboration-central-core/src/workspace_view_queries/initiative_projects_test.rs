use super::histories::{Sequence, context, populate};
use super::tests::{bound, database, id, plan, read, statement};
use crate::workspace_read_queries::read_statement;
use crate::workspace_rule_dispatch::ResolvedOperation;
use crate::workspace_rule_inputs::run_rule;
use sqlx::{Connection, SqliteConnection};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use workspace_model::{self as m, WorkspaceOperation as Op};

async fn seeded() -> SqliteConnection {
    let mut db = database().await;
    populate(
        &mut db,
        Sequence {
            needle: "Roadmap",
            actions: &[],
            mark: 1,
            archive: false,
            remove: false,
        },
        false,
    )
    .await;
    db
}

fn show_initiative() -> central_storage::Statement {
    statement(&Op::Show {
        item: m::ItemRef::Initiative(id(15)),
    })
}

async fn reorder(db: &mut SqliteConnection, change: u64, order: &[u64]) {
    let ctx = context(2, change);
    let project_ids: Vec<m::ProjectId> = order.iter().copied().map(id).collect();
    let operation = Op::SetInitiativeProjects {
        initiative_id: id(15),
        project_ids: project_ids.clone(),
    };
    let rows = read(
        db,
        read_statement(&ctx.workspace_id, &ctx.actor, &operation).unwrap(),
    )
    .await;
    let resolved = ResolvedOperation {
        command: m::WorkspaceCommand::Organization(m::OrganizationCommand::SetInitiativeProjects {
            initiative_id: id(15),
            project_ids: project_ids.clone(),
        }),
        initiative_project_ids: (0..order.len())
            .map(|i| id(change * 10 + u64::try_from(i).unwrap()))
            .collect(),
        creator_missing: false,
        can_manage_workspace: false,
        tag_ids: vec![],
        post_addressee_ids: vec![],
        read_mark_id: id(90),
    };
    let batch = run_rule(&ctx, &resolved, &rows).unwrap().batch;
    let mut transaction = db.begin().await.unwrap();
    for step in batch.statements {
        let result = bound(step.statement.sql, step.statement.args)
            .execute(&mut *transaction)
            .await
            .unwrap();
        assert!(
            step.expect.admits(result.rows_affected()),
            "{}",
            step.statement.sql
        );
    }
    transaction.commit().await.unwrap();
    let shown = read(db, show_initiative()).await;
    assert_eq!(shown.initiatives[0].project_ids, project_ids);
    assert_eq!(shown.high_water.get(), rows.high_water.get() + 1);
    let ordinals = sqlx::query_scalar::<_, i64>(
        "SELECT ordinal FROM workspace_initiative_projects WHERE initiative_id=? ORDER BY ordinal",
    )
    .bind(id::<m::InitiativeId>(15).as_str())
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(
        ordinals,
        (1..=i64::try_from(order.len()).unwrap()).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn swaps_and_removals_preserve_row_identity_and_emit_one_change_each() {
    let mut db = seeded().await;
    reorder(&mut db, 501, &[22, 20, 24]).await;
    reorder(&mut db, 502, &[20, 22]).await;
    let stable = sqlx::query_scalar::<_, String>(
        "SELECT initiative_project_id FROM workspace_initiative_projects ORDER BY ordinal",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(
        stable,
        [
            id::<m::InitiativeProjectId>(5011).to_string(),
            id::<m::InitiativeProjectId>(5010).to_string()
        ]
    );
    let parents = read(
        &mut db,
        read_statement(
            &id(1),
            &id(2),
            &Op::SetProjectStatus {
                project_id: id(22),
                status: m::WorkStatus::Open,
            },
        )
        .unwrap(),
    )
    .await;
    assert_eq!(parents.initiatives[0].initiative_id, id(15));
    let children = read(
        &mut db,
        read_statement(
            &id(1),
            &id(2),
            &Op::SetInitiativeStatus {
                initiative_id: id(15),
                status: m::WorkStatus::Closed,
            },
        )
        .unwrap(),
    )
    .await;
    assert_eq!(children.projects.len(), 2);
    reorder(&mut db, 503, &[]).await;
}

async fn read_cost(size: i64) -> usize {
    let mut db = seeded().await;
    reorder(&mut db, 501, &[24, 20]).await;
    sqlx::query(
        "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<?)
        INSERT INTO workspace_initiatives SELECT printf('019a0000-0000-7000-8001-%012x',x),
        'Other','Other','open','t','t',x+1000 FROM n",
    )
    .bind(size)
    .execute(&mut db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO workspace_initiative_projects
        SELECT initiative_id,initiative_id,?,1,'t','t' FROM workspace_initiatives WHERE created_position>1000")
        .bind(id::<m::ProjectId>(22).as_str()).execute(&mut db).await.unwrap();
    let details = plan(&mut db, show_initiative()).await;
    assert!(
        details
            .contains("SEARCH workspace_initiative_projects USING INDEX initiative_projects_order"),
        "{details}"
    );
    assert!(!details.contains("TEMP B-TREE"), "{details}");
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    db.lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let rows = read(&mut db, show_initiative()).await;
    db.lock_handle().await.unwrap().remove_progress_handler();
    assert_eq!(rows.initiatives[0].project_ids, [id(24), id(20)]);
    let work = steps.load(Ordering::Relaxed);
    eprintln!("initiative_show unrelated={size} steps={work} plan={details}");
    work
}

#[tokio::test]
async fn ordered_project_lookup_seeks_one_initiative() {
    let small = read_cost(100).await;
    let large = read_cost(5000).await;
    assert!(
        small > 0 && large > 0 && large < 2 * small,
        "{small} -> {large}"
    );
}
