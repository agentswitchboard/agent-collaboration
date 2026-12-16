use super::{Statement, view_statement};
use central_storage::{ReadOutcome, SqlValue};
use fleet_workspace_access::workspace_row_codec::WorkspaceRows;
use sqlx::{Connection, Row, SqliteConnection};
use workspace_model::{self as m, ListQuery as Q, PostScope};

pub(super) fn id<T: std::str::FromStr>(n: u64) -> T
where
    T::Err: std::fmt::Debug,
{
    format!("019a0000-0000-7000-8000-{n:012x}").parse().unwrap()
}

pub(super) async fn database() -> SqliteConnection {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::workspace_migrator()
        .run(&mut db)
        .await
        .unwrap();
    db
}

pub(super) fn bound(
    sql: &str,
    args: Vec<SqlValue>,
) -> sqlx::query::Query<'_, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    args.into_iter()
        .fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, v| match v {
            SqlValue::Text(x) => q.bind(x),
            SqlValue::Integer(x) => q.bind(i64::from(x)),
            SqlValue::Blob(x) => q.bind(x),
            SqlValue::Null => q.bind(None::<String>),
        })
}

pub(super) async fn read(db: &mut SqliteConnection, statement: Statement) -> WorkspaceRows {
    let rows = bound(statement.sql, statement.args)
        .fetch_all(db)
        .await
        .unwrap_or_else(|e| panic!("{e}: {}", statement.sql));
    WorkspaceRows::decode(ReadOutcome {
        columns: vec!["row_kind".into(), "payload".into()],
        rows: rows
            .iter()
            .map(|r| {
                vec![
                    SqlValue::Text(r.get("row_kind")),
                    SqlValue::Text(r.get("payload")),
                ]
            })
            .collect(),
    })
    .unwrap()
}

pub(super) fn lists(needle: &str) -> Vec<(Q, &'static str)> {
    let text = m::SearchQuery::try_from(needle.to_owned()).unwrap();
    let mut queries = vec![
        (Q::Initiatives, "initiatives_by_position"),
        (Q::Projects { area_id: id(10) }, "projects_by_area_position"),
        (
            Q::Deliverables { project_id: id(20) },
            "deliverables_by_project_position",
        ),
        (
            Q::Issues {
                deliverable_id: id(30),
            },
            "issues_by_deliverable_position",
        ),
        (
            Q::ProjectIssues { project_id: id(20) },
            "deliverables_by_project_position",
        ),
        (
            Q::WorkLog {
                project_id: id(20),
                tags: vec![],
            },
            "work_log_by_project_position",
        ),
        (
            Q::WorkLog {
                project_id: id(20),
                tags: vec![
                    "z".to_owned().try_into().unwrap(),
                    "a".to_owned().try_into().unwrap(),
                ],
            },
            "work_log_by_project_position",
        ),
        (Q::Backlog { area_id: id(10) }, "backlog_by_area_position"),
        (
            Q::ReferencesTo {
                item: m::ItemRef::Thread(id(40)),
            },
            "item_references_by_target_position",
        ),
        (
            Q::ReferencesFrom {
                item: m::ItemRef::Thread(id(40)),
            },
            "item_references_by_source_position",
        ),
        (
            Q::Links {
                item: m::ItemRef::Thread(id(40)),
            },
            "links_by_source_position",
        ),
    ];
    for all in [false, true] {
        let areas = if all {
            "areas_by_position"
        } else {
            "areas_open_by_position"
        };
        queries.extend([
            (
                Q::Areas {
                    include_archived: all,
                },
                areas,
            ),
            (
                Q::ThreadMembers {
                    thread_id: id(40),
                    include_left: all,
                },
                if all {
                    "thread_members_by_thread_position"
                } else {
                    "thread_members_joined_by_thread_position"
                },
            ),
            (
                Q::ProjectRoles {
                    project_id: id(20),
                    include_ended: all,
                },
                if all {
                    "project_roles_by_project_position"
                } else {
                    "project_roles_active_by_project_position"
                },
            ),
            (
                Q::DeliverableRoles {
                    deliverable_id: id(30),
                    include_ended: all,
                },
                if all {
                    "deliverable_roles_by_deliverable_position"
                } else {
                    "deliverable_roles_active_by_deliverable_position"
                },
            ),
        ]);
        for area_id in [None, Some(id(10))] {
            let index = if all {
                "thread_members_active_by_actor"
            } else if area_id.is_some() {
                "threads_by_area_position"
            } else {
                "threads_by_position"
            };
            queries.push((
                Q::Threads {
                    area_id,
                    followed_only: all,
                },
                index,
            ));
        }
        for (item_kind, index) in [
            (m::SearchableKind::Area, areas),
            (m::SearchableKind::Project, "projects_by_position"),
            (m::SearchableKind::Initiative, "initiatives_by_position"),
            (m::SearchableKind::All, areas),
        ] {
            queries.push((
                Q::SearchItems {
                    text: text.clone(),
                    item_kind,
                    include_archived: all,
                },
                index,
            ));
        }
    }
    for (scope, index) in [
        (PostScope::Workspace, "posts_by_position"),
        (
            PostScope::Thread { thread_id: id(40) },
            "posts_by_thread_position",
        ),
        (
            PostScope::Area { area_id: id(10) },
            "threads_by_area_position",
        ),
    ] {
        queries.push((
            Q::Posts {
                scope: scope.clone(),
            },
            index,
        ));
        queries.push((
            Q::SearchPosts {
                scope,
                text: text.clone(),
            },
            index,
        ));
    }
    queries
}

pub(super) fn shows() -> Vec<(m::ItemRef, &'static str)> {
    use m::ItemRef::*;
    vec![
        (Area(id(10)), "areas"),
        (Initiative(id(15)), "initiatives"),
        (Project(id(20)), "projects"),
        (Deliverable(id(30)), "deliverables"),
        (Issue(id(31)), "issues"),
        (Thread(id(40)), "threads"),
        (Post(id(41)), "posts"),
        (ThreadMember(id(42)), "thread_members"),
        (ProjectRole(id(21)), "project_roles"),
        (DeliverableRole(id(51)), "deliverable_roles"),
        (WorkLogEntry(id(60)), "work_log_entries"),
        (BacklogItem(id(70)), "backlog_items"),
        (Reference(id(71)), "item_references"),
        (Link(id(80)), "links"),
    ]
}

pub(super) fn statement(op: &m::WorkspaceOperation) -> Statement {
    view_statement(&id(1), &id(2), op).unwrap()
}

// Count the terms at each SELECT nesting level independently. SQL literals
// contain JSON and escaped search patterns, so skip quoted text first.
pub(super) fn check_compounds(sql: &str) {
    let unquoted = sql.split('\'').step_by(2).collect::<Vec<_>>().join(" ");
    let mut levels = vec![1];
    for token in unquoted
        .replace('(', " ( ")
        .replace(')', " ) ")
        .split_whitespace()
    {
        match token {
            "(" => levels.push(1),
            ")" => {
                levels.pop().unwrap();
            }
            "UNION" | "EXCEPT" | "INTERSECT" => {
                let terms = levels.last_mut().unwrap();
                *terms += 1;
                assert!(*terms <= 5, "workerd compound limit: {sql}");
            }
            _ => {}
        }
    }
    assert_eq!(levels.len(), 1);
}

pub(super) async fn plan(db: &mut SqliteConnection, query: Statement) -> String {
    check_compounds(query.sql);
    let sql = format!("EXPLAIN QUERY PLAN {}", query.sql);
    bound(&sql, query.args)
        .fetch_all(db)
        .await
        .unwrap_or_else(|e| panic!("{e}: {sql}"))
        .iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect::<Vec<_>>()
        .join(" | ")
}
