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

use central_storage::StoreReply;

async fn before_positions(f: &Fixture, call: StoreCall) -> StoreReply {
    let runtime = f.host.central(&f.caller.organization_id).await;
    let answer: Result<StoreReply, StoreFailure> = runtime
        .control(
            "store-before-positions",
            &serde_json::json!({"workspace":f.workspace,"call":call}),
        )
        .await
        .unwrap();
    answer.unwrap()
}

async fn seed_and_evict(f: &Fixture, rows: Vec<SeedStatement>) {
    let reply = before_positions(f, StoreCall::Batch(seed_batch(rows))).await;
    assert!(
        matches!(reply, StoreReply::Batch(BatchOutcome::Applied { .. })),
        "{reply:?}"
    );
    check_v2(f).await;
    evict(f).await;
}

async fn check_v2(f: &Fixture) {
    let StoreReply::Read(history) = before_positions(f, StoreCall::Read(query(VERSIONS))).await
    else {
        panic!("missing history")
    };
    assert_eq!(history.rows, [[number(1)], [number(2)]]);
    let StoreReply::Read(columns) =
        before_positions(f, StoreCall::Read(query(PARTIAL_COLUMNS))).await
    else {
        panic!("missing schema")
    };
    assert!(columns.rows.is_empty());
}

async fn evict(f: &Fixture) {
    let runtime = f.host.central(&f.caller.organization_id).await;
    assert!(
        runtime
            .control::<bool>("reset-store", &f.workspace)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn populated_workspace_survives_eviction_and_continues_positions() {
    let f = Fixture::new().await;
    seed_and_evict(&f, populated_workspace()).await;
    check_reads(&f).await;
    let runtime = f.host.central(&f.caller.organization_id).await;
    let history = runtime
        .inspect_workspace(&f.workspace, query(VERSIONS))
        .await
        .unwrap();
    assert_eq!(
        history.rows,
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
        let rows = runtime
            .inspect_workspace(&f.workspace, query(table.read))
            .await
            .unwrap()
            .rows;
        assert_eq!(
            rows,
            table
                .expected_positions()
                .map(|(key, pos)| vec![text(key), number(pos)]),
            "{}",
            table.table
        );
    }
    append_records(&f).await;
    evict(&f).await;
    for (index, next) in [(0, 45), (6, 46), (11, 3), (12, 3), (13, 3)] {
        let table = &TABLES[index];
        let rows = runtime
            .inspect_workspace(&f.workspace, query(table.read))
            .await
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 3, "{}", table.table);
        for (key, pos) in table.expected_positions() {
            assert!(rows.contains(&vec![text(key), number(pos)]));
        }
        assert!(
            rows.iter().any(|r| r[1] == number(next)),
            "{}: {rows:?}",
            table.table
        );
    }
    f.host.close().await;
}

#[tokio::test]
async fn orphan_rolls_back_workspace_schema_and_history() {
    let f = Fixture::new().await;
    seed_and_evict(&f, vec![TABLES[0].seed_row(0, 0)]).await;
    let runtime = f.host.central(&f.caller.organization_id).await;
    assert_eq!(
        runtime
            .inspect_workspace(&f.workspace, query(VERSIONS))
            .await,
        Err(StoreFailure::Unavailable)
    );
    evict(&f).await;
    check_v2(&f).await;
    f.host.close().await;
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
