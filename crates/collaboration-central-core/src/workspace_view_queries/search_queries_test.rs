//! Full-table oracle for the split reads. Never use the production selectors,
//! cursor SQL, or denormalized positions to compute the expected page.
use super::histories::{Sequence, context, populate};
use super::tests::{database, id, lists, read, shows};
use super::text;
use crate::workspace_item_reads::read_answer;
use crate::workspace_read_queries::read_statement;
use central_engine_test_support::reach::ReachTracker;
use central_storage::Statement;
use fleet_workspace_access::workspace_row_codec::WorkspaceRows;
use hegel::generators as gs;
use sqlx::{Connection, SqliteConnection};
use workspace_model::{self as m, ItemView, WorkspaceAnswer as Answer, WorkspaceOperation as Op};
use workspace_rules::{self as rules, PositionedItem, WriteContext};

macro_rules! scan {
    ($($kind:ident),+) => {
        concat!("SELECT * FROM (SELECT NULL AS row_kind,NULL AS payload WHERE 0",$(" UNION ALL ",project_rows!($kind)),+,")")
    }
}

// Rowid order is insertion order for these append-only tables. End and
// leave operations update a row in place. No production query relies on it.
macro_rules! by_insertion {
    ($kind:ident) => {
        concat!("SELECT * FROM (", project_rows!($kind), " ORDER BY rowid)")
    };
}

const FULL: &str = concat!(
    "WITH inbox_changes AS (SELECT * FROM workspace_changes) ",
    scan!(area, initiative, project, deliverable),
    " UNION ALL ",
    scan!(dependency, issue, thread, post),
    " UNION ALL ",
    scan!(entry, backlog, reference, link),
    " UNION ALL ",
    scan!(mark, change, highWater),
    " UNION ALL SELECT * FROM (",
    by_insertion!(projectRole),
    " UNION ALL ",
    by_insertion!(deliverableRole),
    " UNION ALL ",
    by_insertion!(member),
    ")"
);

async fn full_workspace(db: &mut SqliteConnection, ctx: &WriteContext) -> WorkspaceRows {
    let rows = read(
        db,
        Statement {
            sql: FULL,
            args: vec![text(&ctx.workspace_id)],
        },
    )
    .await;
    for (_, table) in shows() {
        let query = format!("SELECT COUNT(*) FROM workspace_{table} WHERE created_position <= 0");
        let count = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(query))
            .fetch_one(&mut *db)
            .await
            .unwrap();
        assert_eq!(count, 0, "missing creation position in {table}");
    }
    let entry = rows.entries.iter().find(|e| e.entry_id == id(60)).unwrap();
    assert_eq!(
        entry
            .tags
            .iter()
            .map(m::TrailTag::as_str)
            .collect::<Vec<_>>(),
        ["z", "a"]
    );
    rows
}

fn all_items(rows: &WorkspaceRows, ctx: &WriteContext) -> Vec<PositionedItem<ItemView>> {
    let mut items = Vec::new();
    let mut created = |item: ItemView| {
        let position = rows.created_position(&item.item_ref()).unwrap();
        items.push(PositionedItem { position, item });
    };
    macro_rules! add {
        ($field:ident,$variant:ident) => {
            for row in &rows.$field {
                created(ItemView::$variant(row.clone()));
            }
        };
    }
    add!(areas, Area);
    add!(initiatives, Initiative);
    add!(projects, Project);
    add!(issues, Issue);
    add!(posts, Post);
    add!(entries, WorkLogEntry);
    add!(backlog, BacklogItem);
    add!(references, Reference);
    add!(links, Link);
    for row in &rows.deliverables {
        created(ItemView::Deliverable {
            view: rules::deliverable_view(row, &rows.issues),
            blocked_by: rules::blocked_by(&row.deliverable_id, &rows.dependencies),
        });
    }
    for thread in &rows.threads {
        created(rules::thread_view(
            thread,
            &ctx.actor,
            &rows.members,
            &rows.marks,
            rows.high_water,
        ));
    }
    for table in [
        rows.project_roles
            .iter()
            .cloned()
            .map(ItemView::ProjectRole)
            .collect::<Vec<_>>(),
        rows.deliverable_roles
            .iter()
            .cloned()
            .map(ItemView::DeliverableRole)
            .collect(),
        rows.members
            .iter()
            .cloned()
            .map(ItemView::ThreadMember)
            .collect(),
    ] {
        for (ordinal, item) in (1_u64..).zip(table) {
            items.push(PositionedItem {
                position: ordinal.try_into().unwrap(),
                item,
            });
        }
    }
    items
}

async fn compare(db: &mut SqliteConnection, ctx: &WriteContext, op: Op, expected: Answer) {
    let sql = read_statement(&ctx.workspace_id, &ctx.actor, &op).unwrap();
    let selected = read(db, sql).await;
    let actual = read_answer(ctx, &op, &selected).unwrap();
    assert_eq!(actual, m::WorkspaceResult::Done(expected), "{op:?}");
}

struct PageCase {
    order: m::ListOrder,
    limit: m::PageLimit,
    after: m::ChangePosition,
    actor: u64,
}

async fn check_pages(
    db: &mut SqliteConnection,
    needle: &str,
    page: PageCase,
    reach: &mut ReachTracker,
) {
    let ctx = context(page.actor, 9000);
    let rows = full_workspace(db, &ctx).await;
    let items = all_items(&rows, &ctx);
    // Compare every position, including terminal rows that never yield a cursor.
    for (item, table) in shows() {
        let (kind, _) = item.kind_and_id();
        let key = match table {
            "backlog_items" => "item_id",
            "work_log_entries" => "entry_id",
            "item_references" => "reference_id",
            _ => &format!("{}_id", table.trim_end_matches('s')),
        };
        let query = format!("SELECT {key},created_position FROM workspace_{table}");
        let stored = sqlx::query_as::<_, (String, i64)>(sqlx::AssertSqlSafe(query))
            .fetch_all(&mut *db)
            .await
            .unwrap();
        assert!(!stored.is_empty(), "{table} unexercised");
        for (stored_id, position) in stored {
            let expected = items
                .iter()
                .find(|row| row.item.item_ref().kind_and_id() == (kind, stored_id.as_str()))
                .unwrap();
            assert_eq!(
                u64::try_from(position).unwrap(),
                expected.position.get(),
                "{kind} {stored_id}"
            );
        }
    }
    assert!(rows.members.iter().any(
        |r| r.thread_member_id == id(47) && matches!(r.state, m::MembershipState::Left { .. })
    ));
    assert!(
        rows.members
            .iter()
            .any(|r| r.thread_member_id == id(46) && r.state == m::MembershipState::Joined)
    );
    assert!(rows.project_roles.iter().any(
        |r| r.project_role_id == id(56) && matches!(r.state, m::AssignmentState::Ended { .. })
    ));
    assert!(
        rows.deliverable_roles
            .iter()
            .any(|r| r.deliverable_role_id == id(51) && r.state == m::AssignmentState::Active)
    );
    let views: Vec<_> = items.iter().map(|row| row.item.clone()).collect();
    let deliverables: Vec<_> = rows
        .deliverables
        .iter()
        .map(|row| PositionedItem {
            item: row.clone(),
            position: rows
                .created_position(&m::ItemRef::Deliverable(row.deliverable_id.clone()))
                .unwrap(),
        })
        .collect();
    for (item, _) in shows() {
        let expected = rules::show_item(
            &item,
            &views,
            &rules::DeliverableReads {
                deliverables: &deliverables,
                issues: &rows.issues,
                dependencies: &rows.dependencies,
            },
        )
        .unwrap();
        compare(db, &ctx, Op::Show { item }, Answer::Item { item: expected }).await;
    }
    reach.mark("14 shows");
    let reads = rules::ListReads {
        reader: &ctx.actor,
        items: &items,
        threads: &rows.threads,
        memberships: &rows.members,
        deliverables: &rows.deliverables,
    };
    let limit = page.limit;
    for (query, _) in lists(&needle.to_ascii_lowercase()) {
        let mut cursor = m::ListCursor::start(page.order);
        loop {
            let expected = rules::list_answer(&query, cursor, limit, &reads).unwrap();
            let Answer::Page { items, next_cursor } = &expected else {
                panic!("expected page")
            };
            let next = *next_cursor;
            let nonempty = !items.is_empty();
            compare(
                db,
                &ctx,
                Op::List {
                    query: query.clone(),
                    cursor,
                    limit,
                },
                expected,
            )
            .await;
            if nonempty {
                match &query {
                    m::ListQuery::ThreadMembers {
                        include_left: true, ..
                    } if cursor.position().is_some() => reach.mark("member continuation"),
                    m::ListQuery::SearchPosts {
                        scope: m::PostScope::Area { .. },
                        ..
                    } => reach.mark("area posts"),
                    m::ListQuery::SearchItems {
                        item_kind: m::SearchableKind::Area,
                        ..
                    } if page.order == m::ListOrder::OldestFirst
                        && limit.get() == 1
                        && cursor.position().is_none() =>
                    {
                        reach.mark("description trap")
                    }
                    _ => {}
                }
            }
            let Some(next) = next else { break };
            assert_ne!(next, cursor);
            cursor = next;
        }
    }
    let changes: Vec<_> = rows
        .changes
        .iter()
        .filter_map(|row| {
            Some(rules::ThreadChange {
                thread_id: row.thread_id.clone()?,
                change: row.change().unwrap(),
            })
        })
        .collect();
    for thread_id in [None, Some(id(40)), Some(id(43))] {
        let scope = thread_id
            .as_ref()
            .map_or(rules::InboxScope::Workspace, rules::InboxScope::Thread);
        let mut entries = rules::inbox_page(
            &ctx,
            rules::InboxReads {
                threads: &rows.threads,
                memberships: &rows.members,
                changes: &changes,
                current_items: &views,
                marks: &rows.marks,
            },
            scope,
            page.after,
            limit.lookahead(),
        );
        let read_through = rules::inbox_read_through(&rows.marks, &ctx.actor, scope);
        let more = entries.len() > usize::from(limit.get());
        entries.truncate(usize::from(limit.get()));
        let next_after_position = if more {
            Some(entries.last().unwrap().position)
        } else {
            None
        };
        let removed = entries
            .iter()
            .any(|row| matches!(row.item, ItemView::Removed { .. }));
        let empty = entries.is_empty();
        compare(
            db,
            &ctx,
            Op::Inbox {
                thread_id,
                after: Some(page.after),
                limit,
            },
            Answer::Inbox {
                entries,
                next_after_position,
                read_through,
            },
        )
        .await;
        if removed {
            reach.mark("removed");
        }
        if empty && read_through.get() > 0 {
            reach.mark("mark without entries");
        }
        if more {
            reach.mark("inbox continuation");
        }
    }
    reach.mark("full history");
}

#[test]
fn split_reads_match_the_rules_on_unpaged_histories() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut db = runtime.block_on(database());
    let mut reach = ReachTracker::new(&[
        "14 shows",
        "member continuation",
        "area posts",
        "description trap",
        "removed",
        "mark without entries",
        "inbox continuation",
        "full history",
        "archived",
        "rejoin",
        "regrant",
        "notifications off",
        "escaped",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let needle = case.draw(gs::sampled_from(vec![
            "Needle", "%", "_", "\\", "éA", "'x", "a%_\\",
        ]));
        let actions = case.draw(gs::vecs(gs::integers::<u8>().max_value(5)).max_size(10));
        let mark = case.draw(gs::integers::<u64>().max_value(35));
        let archive = case.draw(gs::booleans());
        let remove = case.draw(gs::booleans());
        let page = PageCase {
            order: case.draw(gs::sampled_from(vec![
                m::ListOrder::OldestFirst,
                m::ListOrder::NewestFirst,
            ])),
            limit: case
                .draw(gs::sampled_from(vec![1_u16, 2, 3, 5, 20, u16::MAX]))
                .try_into()
                .unwrap(),
            after: case
                .draw(gs::integers::<u64>().max_value(42))
                .try_into()
                .unwrap(),
            actor: case.draw(gs::sampled_from(vec![2_u64, 3])),
        };
        runtime.block_on(async {
            let mut tx = db.begin().await.unwrap();
            populate(
                &mut tx,
                Sequence {
                    needle,
                    actions: &actions,
                    mark,
                    archive,
                    remove,
                },
                false,
            )
            .await;
            check_pages(&mut tx, needle, page, &mut reach).await;
            tx.rollback().await.unwrap();
        });
        if archive {
            reach.mark("archived");
        }
        if actions.contains(&2) {
            reach.mark("notifications off");
        }
        if needle.contains(['%', '_', '\\']) {
            reach.mark("escaped");
        }
        reach.mark("rejoin");
        reach.mark("regrant");
    })
    .settings(hegel::Settings::new().test_cases(2000).seed(Some(167)))
    .run();
    eprintln!("Workspace read coverage: {reach:?}");
    reach.assert_all_reached();
}
