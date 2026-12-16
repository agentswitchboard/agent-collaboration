use super::tests::{database, id, lists, plan, shows, statement};
use central_storage::Statement;
use workspace_model::{self as m, ListQuery as Q, PostScope, WorkspaceOperation as Op};

#[tokio::test]
async fn all_pages_bound_the_sort_and_fit_the_worker_compound_limit() {
    let mut db = database().await;
    for (query, index) in lists("needle") {
        for order in [m::ListOrder::OldestFirst, m::ListOrder::NewestFirst] {
            let start = m::ListCursor::start(order);
            for cursor in [start, start.continue_past(5.try_into().unwrap())] {
                let page = statement(&Op::List {
                    query: query.clone(),
                    cursor,
                    limit: 2.try_into().unwrap(),
                });
                let sql = page.sql;
                let details = plan(&mut db, page).await;
                let require = |wanted: &str| {
                    assert!(
                        details.contains(wanted),
                        "{query:?} {cursor:?} missing {wanted}: {details}"
                    )
                };
                require(&format!("INDEX {index} "));
                match &query {
                    Q::Threads {
                        followed_only: true,
                        ..
                    } => {
                        assert!(details.replace("COVERING INDEX","INDEX").contains("SEARCH m USING INDEX thread_members_active_by_actor (actor_identity_id=?)"),"{details}");
                        require(
                            "SEARCH t USING INDEX sqlite_autoindex_workspace_threads_1 (thread_id=?)",
                        );
                        assert!(
                            !details.contains("SCAN t ")
                                && !details.contains("SCAN workspace_threads"),
                            "{details}"
                        );
                        check_membership_cursor(&mut db, sql).await;
                    }
                    Q::ProjectIssues { .. } => {
                        require("SEARCH d USING INDEX deliverables_by_project_position");
                        require("SEARCH i USING INDEX issues_by_deliverable_position");
                    }
                    Q::Posts {
                        scope: PostScope::Area { .. },
                    }
                    | Q::SearchPosts {
                        scope: PostScope::Area { .. },
                        ..
                    } => {
                        require("SEARCH t USING INDEX threads_by_area_position");
                        require("SEARCH p USING INDEX posts_by_thread_position");
                    }
                    Q::SearchItems {
                        item_kind: m::SearchableKind::All,
                        ..
                    } => {
                        require("INDEX initiatives_by_position");
                        require("INDEX projects_by_position");
                        assert_eq!(sql.matches("LIMIT ?3").count(), 4);
                    }
                    _ => {
                        assert!(
                            !details.contains("TEMP B-TREE FOR ORDER BY"),
                            "{query:?}: {details}"
                        );
                        if cursor.position().is_some() {
                            let comparison = match order {
                                m::ListOrder::NewestFirst => "created_position<?",
                                m::ListOrder::OldestFirst => "created_position>?",
                            };
                            require(comparison);
                        }
                    }
                }
                if matches!(&query, Q::WorkLog { .. }) {
                    require("work_log_tags_by_entry");
                }
            }
        }
    }
}

#[tokio::test]
async fn show_seeks_each_primary_key_and_inbox_drives_from_followed_threads() {
    let mut db = database().await;
    for (item, table) in shows() {
        let point = statement(&Op::Show { item });
        if table == "deliverables" {
            assert!(!point.sql.contains("workspace_changes"));
        }
        let details = plan(&mut db, point).await;
        assert!(
            details.split(" | ").any(|step| step.starts_with("SEARCH ")
                && step.contains(&format!("sqlite_autoindex_workspace_{table}_1"))),
            "{table}: {details}"
        );
    }
    for thread_id in [None, Some(id(40))] {
        let scoped = thread_id.is_some();
        let inbox = statement(&Op::Inbox {
            after: None,
            limit: 2.try_into().unwrap(),
            thread_id,
        });
        let details = plan(&mut db, inbox).await;
        assert!(!details.contains("SCAN workspace_threads"), "{details}");
        assert!(
            details.split(" | ").any(|step| {
                step.starts_with("SEARCH workspace_read_marks USING ")
                    && step
                        .contains("INDEX read_marks_non_canonical_by_actor (actor_identity_id=?)")
            }),
            "the malformed-scope probe must seek by caller: {details}"
        );
        assert!(
            details.contains("SEARCH c USING INDEX changes_by_thread (thread_id=? AND position>?)"),
            "{details}"
        );
        let seeks = if scoped {
            [
                "sqlite_autoindex_workspace_threads_1 (thread_id=?)",
                "thread_members_current (thread_id=? AND actor_identity_id=?)",
            ]
        } else {
            [
                "threads_by_creator (creator=?)",
                "thread_members_active_by_actor (actor_identity_id=?)",
            ]
        };
        for seek in seeks {
            assert!(
                details
                    .split(" | ")
                    .any(|step| step.starts_with("SEARCH workspace_") && step.contains(seek)),
                "{details}"
            );
        }
    }
}

#[tokio::test]
async fn write_inputs_seek_active_roles_relations_and_change_ranges() {
    let mut db = database().await;
    for (sql, required) in [
        (
            include_str!("../workspace_sql/relations.sql"),
            &["work_log_tags_by_entry"][..],
        ),
        (
            include_str!("../workspace_sql/work_log.sql"),
            &["work_log_tags_by_entry"],
        ),
        (
            include_str!("../workspace_sql/drain.sql"),
            &[
                "changes_position",
                "thread_members_joined_by_thread_position",
                "project_roles_one_active",
                "deliverable_roles_one_active",
            ],
        ),
        (
            include_str!("../workspace_sql/statuses.sql"),
            &[
                "deliverables_by_project_position",
                "issues_by_deliverable_position",
            ],
        ),
        (
            include_str!("../workspace_sql/organization.sql"),
            &["deliverables_by_project_position"],
        ),
        (
            include_str!("../workspace_sql/dependencies.sql"),
            &[
                "deliverables_by_project_position",
                "deliverable_dependencies_pair",
            ],
        ),
    ] {
        let details = plan(&mut db, Statement { sql, args: vec![] }).await;
        assert!(!details.contains("SCAN workspace_changes"), "{details}");
        if sql == include_str!("../workspace_sql/drain.sql") {
            for step in details.split(" | ") {
                if let Some(table) = step
                    .strip_prefix("SCAN ")
                    .and_then(|s| s.split_whitespace().next())
                {
                    assert!(
                        !table.starts_with("workspace_")
                            && !matches!(table, "wp" | "t" | "m" | "r"),
                        "{details}"
                    );
                }
            }
        }
        for index in required {
            assert!(
                details.contains(&format!("INDEX {index} ")),
                "{index}: {details}"
            );
        }
    }
    for sql in [
        include_str!("../workspace_sql/work_log.sql"),
        include_str!("../workspace_sql/relations.sql"),
        project_rows!(entry),
    ] {
        assert!(
            sql.contains("json_group_array(g.tag ORDER BY g.work_log_tag_id)"),
            "{sql}"
        );
    }
    for sql in [
        include_str!("../workspace_sql/roles.sql"),
        include_str!("../workspace_sql/threads.sql"),
    ] {
        let details = plan(&mut db, Statement { sql, args: vec![] }).await;
        assert!(!details.contains("SCAN workspace_changes"), "{details}");
        assert!(!details.contains("SCAN r "), "{details}");
        for (column, indexes) in [
            (
                "project_id",
                [
                    "project_roles_one_active",
                    "project_roles_active_by_project_position",
                ],
            ),
            (
                "deliverable_id",
                [
                    "deliverable_roles_one_active",
                    "deliverable_roles_active_by_deliverable_position",
                ],
            ),
        ] {
            assert!(
                indexes
                    .iter()
                    .any(|index| details
                        .contains(&format!("SEARCH r USING INDEX {index} ({column}=?)"))),
                "{details}"
            );
        }
    }
}

// Isolate the actual page selector. Hydration must separately read the
// membership payload and would otherwise hide a table read in the walk.
async fn check_membership_cursor(db: &mut sqlx::SqliteConnection, sql: &str) {
    use sqlx::Row;
    let select = sql
        .split_once(" AS MATERIALIZED (")
        .unwrap()
        .1
        .split_once(") SELECT ")
        .unwrap()
        .0;
    let code = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN {select}")))
        .fetch_all(&mut *db)
        .await
        .unwrap();
    let roots=sqlx::query("SELECT name,rootpage FROM sqlite_schema WHERE name IN ('workspace_thread_members','thread_members_active_by_actor')").fetch_all(db).await.unwrap();
    assert_eq!(roots.len(), 2);
    for root in roots {
        let index = root.get::<String, _>("name") == "thread_members_active_by_actor";
        let cursors: Vec<i64> = code
            .iter()
            .filter(|op| {
                op.get::<String, _>("opcode") == "OpenRead"
                    && op.get::<i64, _>("p2") == root.get::<i64, _>("rootpage")
            })
            .map(|op| op.get("p1"))
            .collect();
        let reads = code
            .iter()
            .filter(|op| {
                cursors.contains(&op.get::<i64, _>("p1"))
                    && op.get::<String, _>("opcode") == "Column"
            })
            .map(|op| op.get::<i64, _>("p2"))
            .collect::<Vec<_>>();
        if index {
            assert!(
                reads.contains(&1),
                "missing thread_id from index: {reads:?}"
            );
        } else {
            assert!(reads.is_empty(), "membership table columns read: {reads:?}");
        }
    }
}
