use super::*;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, StatementBatch,
};
use fleet_storage_schema::workspace_migrations::positions_fixture::*;

fn query(sql: &'static str) -> Statement {
    Statement { sql, args: vec![] }
}

fn seed_batch(rows: Vec<SeedStatement>) -> StatementBatch {
    StatementBatch {
        statements: rows
            .into_iter()
            .map(|(sql, args)| GuardedStatement {
                statement: Statement {
                    sql,
                    args: args.into_iter().map(text).collect(),
                },
                expect: RowExpectation::Exactly(1),
            })
            .collect(),
        alarm: AlarmUpdate::Unchanged,
    }
}

fn number(position: i64) -> SqlValue {
    SqlValue::Integer(position.try_into().unwrap())
}

use central_storage::StoreFailure;

fn workspace_path(f: &Fixture) -> std::path::PathBuf {
    f.root
        .path()
        .join("workspace-stores")
        .join(format!("{}.sqlite", f.workspace))
}

async fn seed_v2(path: &std::path::Path, rows: Vec<SeedStatement>) {
    tokio::fs::create_dir_all(path.parent().unwrap())
        .await
        .unwrap();
    let owner = ObjectStorage::new(
        path.to_owned(),
        Arc::new(workspace_migrations::before_workspace_positions_migrator()),
    );
    assert_eq!(
        owner.read(query(VERSIONS)).await.unwrap().rows,
        [[number(1)], [number(2)]]
    );
    let result = owner.run_batch(seed_batch(rows)).await.unwrap();
    assert!(matches!(result, BatchOutcome::Applied { .. }), "{result:?}");
    owner.close().await;
}

async fn inspect(f: &Fixture, sql: &'static str) -> Vec<Vec<SqlValue>> {
    f.host
        .central(f.caller.organization_id())
        .await
        .unwrap()
        .runtime()
        .inspect_workspace(&f.workspace, query(sql))
        .await
        .unwrap()
        .rows
}

#[tokio::test]
async fn populated_workspace_survives_reopen_and_continues_positions() {
    let mut f = Fixture::new().await;
    f.host.close().await;
    seed_v2(&workspace_path(&f), populated_workspace()).await;
    f.reopen().await;
    check_reads(&f).await;
    assert_eq!(
        inspect(&f, VERSIONS).await,
        [
            [number(1)],
            [number(2)],
            [number(3)],
            [number(4)],
            [number(20261229164400)],
            [number(20261229164401)],
            [number(20261230020000)]
        ]
    );
    for table in TABLES {
        let expected = table
            .expected_positions()
            .map(|(key, pos)| vec![text(key), number(pos)]);
        assert_eq!(inspect(&f, table.read).await, expected, "{}", table.table);
    }
    let reply = f
        .call(
            0,
            m::WorkspaceOperation::Inbox {
                thread_id: Some(id(600)),
                after: None,
                limit: 100.try_into().unwrap(),
            },
        )
        .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Inbox { entries, .. }) = reply.result else {
        panic!("inbox: {reply:?}")
    };
    assert_eq!(
        entries.iter().map(|e| e.position.get()).collect::<Vec<_>>(),
        [23, 24, 27, 28]
    );

    append_records(&f).await;
    f.reopen().await;
    for (index, next) in [(0, 45), (6, 46), (11, 3), (12, 3), (13, 3)] {
        let table = &TABLES[index];
        let mut rows = inspect(&f, table.read).await;
        assert_eq!(rows.len(), 3);
        let added = rows.pop().unwrap();
        assert_eq!(added[1], number(next), "{}", table.table);
        assert_eq!(
            rows,
            table
                .expected_positions()
                .map(|(key, pos)| vec![text(key), number(pos)])
        );
    }
    f.host.close().await;
}

#[tokio::test]
async fn orphan_rolls_back_workspace_schema_and_history() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("workspace.sqlite");
    seed_v2(&path, vec![TABLES[0].seed_row(0, 0)]).await;
    let owner = ObjectStorage::new(
        path.clone(),
        Arc::new(workspace_migrations::workspace_migrator()),
    );
    assert_eq!(
        owner.read(query(VERSIONS)).await,
        Err(StoreFailure::Unavailable)
    );
    owner.close().await;
    let old = ObjectStorage::new(
        path,
        Arc::new(workspace_migrations::before_workspace_positions_migrator()),
    );
    assert_eq!(
        old.read(query(VERSIONS)).await.unwrap().rows,
        [[number(1)], [number(2)]]
    );
    assert!(
        old.read(query(PARTIAL_COLUMNS))
            .await
            .unwrap()
            .rows
            .is_empty()
    );
    old.close().await;
}
async fn check_reads(f: &Fixture) {
    for query in [
        m::ListQuery::Areas {
            include_archived: false,
        },
        m::ListQuery::SearchItems {
            text: "Atlas".to_owned().try_into().unwrap(),
            item_kind: m::SearchableKind::Area,
            include_archived: false,
        },
    ] {
        let reply = f
            .call(
                0,
                m::WorkspaceOperation::List {
                    query,
                    cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
                    limit: 10.try_into().unwrap(),
                },
            )
            .await;
        let m::WorkspaceResult::Done(m::WorkspaceAnswer::Page {
            items,
            next_cursor: None,
        }) = reply.result
        else {
            panic!("list: {reply:?}")
        };
        assert_eq!(
            items.iter().map(m::ItemView::item_ref).collect::<Vec<_>>(),
            [m::ItemRef::Area(id(101)), m::ItemRef::Area(id(100))]
        );
    }
    let post = m::ItemRef::Post(id(700));
    let reply = f
        .call(0, m::WorkspaceOperation::Show { item: post.clone() })
        .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Item { item }) = reply.result else {
        panic!("show: {reply:?}")
    };
    assert_eq!(item.item_ref(), post);
}

async fn append_records(f: &Fixture) {
    f.area(9001).await;
    let post = f
        .call(
            9002,
            m::WorkspaceOperation::ThreadPost {
                thread_id: id(600),
                body: "New post".to_owned().try_into().unwrap(),
                addressees: vec![],
            },
        )
        .await;
    assert!(
        matches!(&post.result,m::WorkspaceResult::Done(m::WorkspaceAnswer::Created{item:m::ItemRef::Post(_),position}) if position.get()==46),
        "{post:?}"
    );
    for (request, operation) in [
        (
            9003,
            m::WorkspaceOperation::JoinThread {
                thread_id: id(601),
                role: m::MemberRole::Observer,
            },
        ),
        (
            9004,
            m::WorkspaceOperation::GrantProjectRole {
                project_id: id(200),
                role: m::ProjectRole::Advisor,
                holder: m::ActorRef::Me,
            },
        ),
        (
            9005,
            m::WorkspaceOperation::GrantDeliverableRole {
                deliverable_id: id(400),
                role: m::DeliverableRole::Reviewer,
                holder: m::ActorRef::Me,
            },
        ),
    ] {
        let reply = f.call(request, operation).await;
        assert!(
            matches!(
                reply.result,
                m::WorkspaceResult::Done(m::WorkspaceAnswer::Updated { .. })
            ),
            "{reply:?}"
        );
    }
}

#[derive(Default, Debug)]
struct Reach {
    cases: usize,
    empty_tables: usize,
    multi_row_tables: usize,
    edits: usize,
    reversed_members_and_roles: [usize; 3],
}

#[derive(Default)]
struct History {
    statements: Vec<SeedStatement>,
    positions: [Vec<(String, i64)>; 14],
    last_change: i64,
    edits: usize,
    reversed: [bool; 3],
}

fn draw_history(tc: &hegel::TestCase) -> History {
    use hegel::generators as gs;
    let mut history = History::default();
    for table in TABLES {
        let parents = table.parent.map(|parent| history.positions[parent].len());
        // A current role or membership must have its own parent in this fixture.
        let max = match (parents, table.item_kind) {
            (Some(0), _) => 0,
            (Some(count), None) => count,
            _ => 4,
        };
        let count = if max == 0 {
            0
        } else {
            tc.draw(gs::integers::<usize>().min_value(0).max_value(max))
        };
        let mut order: Vec<_> = (0..count).collect();
        for end in (1..count).rev() {
            let chosen = tc.draw(gs::integers::<usize>().min_value(0).max_value(end));
            order.swap(end, chosen);
        }
        let expected = &mut history.positions[table.index];
        if table.item_kind.is_none() {
            history.reversed[table.index - 11] = !order.is_sorted();
        }
        for row in order {
            history
                .statements
                .push(table.seed_row(row, row % parents.unwrap_or(1)));
            let Some(kind) = table.item_kind else {
                expected.push((table.id(row), 0));
                continue;
            };
            history.last_change += 1;
            expected.push((table.id(row), history.last_change));
            let event = if kind == "post" { "posted" } else { "created" };
            history
                .statements
                .push(table.seed_change(row, history.last_change, kind, event));
            if tc.draw(gs::booleans()) {
                history.edits += 1;
                history.last_change += 1;
                let edit = if tc.draw(gs::booleans()) {
                    "updated"
                } else {
                    "stateChanged"
                };
                history
                    .statements
                    .push(table.seed_change(row, history.last_change, kind, edit));
            }
        }
        expected.sort_unstable();
        if table.item_kind.is_none() {
            for (rank, (_, position)) in (1_i64..).zip(expected) {
                *position = rank;
            }
        }
    }
    history
}

async fn verify_history(history: &History) {
    use sqlx::{Connection, SqliteConnection};
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    workspace_migrations::before_workspace_positions_migrator()
        .run(&mut db)
        .await
        .unwrap();
    for (sql, args) in &history.statements {
        let query = args
            .iter()
            .fold(sqlx::query(*sql), |query, arg| query.bind(arg));
        assert_eq!(query.execute(&mut db).await.unwrap().rows_affected(), 1);
    }
    workspace_migrations::workspace_migrator()
        .run(&mut db)
        .await
        .unwrap();
    for (table, expected) in TABLES.iter().zip(&history.positions) {
        let actual = sqlx::query_as::<_, (String, i64)>(table.read)
            .fetch_all(&mut db)
            .await
            .unwrap();
        assert_eq!(&actual, expected, "{}", table.table);
        let mut seen = std::collections::BTreeSet::new();
        for (_, position) in actual {
            assert!(
                position > 0 && seen.insert(position),
                "{}: {position}",
                table.table
            );
        }
    }
    // Exercise the next global position against the migrated unique index.
    let position = sqlx::query_scalar::<_, i64>(
        "INSERT INTO workspace_areas VALUES (?,'Next','Planning','open',?2,?2,\
         (SELECT COALESCE(MAX(position),0)+1 FROM workspace_changes)) RETURNING created_position",
    )
    .bind(TABLES[0].id(99))
    .bind("2026-01-02T00:00:00.000Z")
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(position, history.last_change + 1);
}

#[test]
fn workspace_positions_backfill_pbt_matches_oracle() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reach = Reach::default();
    hegel::Hegel::new(|tc| {
        let history = draw_history(&tc);
        runtime.block_on(verify_history(&history));
        reach.cases += 1;
        for rows in history.positions {
            reach.empty_tables += usize::from(rows.is_empty());
            reach.multi_row_tables += usize::from(rows.len() > 1);
        }
        reach.edits += history.edits;
        for (count, reversed) in reach
            .reversed_members_and_roles
            .iter_mut()
            .zip(history.reversed)
        {
            *count += usize::from(reversed);
        }
    })
    .settings(hegel::Settings::new().test_cases(128))
    .run();
    eprintln!("workspace positions generated reach: {reach:?}");
    assert!(
        reach.cases >= 100
            && reach.empty_tables > 0
            && reach.multi_row_tables > 0
            && reach.edits > 0
    );
    assert!(reach.reversed_members_and_roles.iter().all(|&n| n > 0));
}
