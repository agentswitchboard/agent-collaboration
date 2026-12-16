use super::search_queries::post_sql;
use super::{ActorIdentityId, SqlValue, StoreFailure, corrupt, search_queries, text};
use workspace_model::{ListCursor, ListQuery};

macro_rules! single_kind {
    ($cursor:expr, $kind:literal, $projection:ident, $id:literal, $source:literal) => {
        ordered_page!(
            $cursor,
            concat!(
                "SELECT '",
                $kind,
                "',",
                $id,
                ",created_position FROM ",
                $source
            ),
            "created_position",
            concat!(
                project_rows!($projection),
                " WHERE ",
                $id,
                " IN (SELECT id FROM selected)"
            )
        )
    };
}

macro_rules! threads {
    ($cursor:expr, $source:literal) => {
        ordered_page!($cursor,
            concat!("SELECT 'thread',t.thread_id,t.created_position FROM ", $source),
            "t.created_position",
            concat!(
                project_rows!(thread), " WHERE t.thread_id IN (SELECT id FROM selected) UNION ALL ",
                project_rows!(member), " WHERE m.thread_id IN (SELECT id FROM selected) AND m.actor_identity_id=?4 AND m.left_at IS NULL UNION ALL ",
                project_rows!(mark), " WHERE m.actor_identity_id=?4 AND m.scope IN (SELECT json_object('kind','thread','thread_id',id) FROM selected)"
            )
        )
    };
}

pub(super) fn list_sql(
    query: &ListQuery,
    cursor: ListCursor,
    actor: &ActorIdentityId,
    args: &mut Vec<SqlValue>,
) -> Result<&'static str, StoreFailure> {
    use ListQuery as Q;
    let sql = match query {
        Q::Areas {
            include_archived: true,
        } => single_kind!(cursor, "area", area, "area_id", "workspace_areas WHERE 1"),
        Q::Areas {
            include_archived: false,
        } => single_kind!(
            cursor,
            "area",
            area,
            "area_id",
            "workspace_areas WHERE state='open'"
        ),
        Q::Initiatives => single_kind!(
            cursor,
            "initiative",
            initiative,
            "initiative_id",
            "workspace_initiatives WHERE 1"
        ),
        Q::Projects { area_id } => {
            args.push(text(area_id));
            single_kind!(
                cursor,
                "project",
                project,
                "project_id",
                "workspace_projects WHERE area_id=?4"
            )
        }
        Q::Threads {
            area_id,
            followed_only,
        } => {
            args.push(text(actor));
            if let Some(id) = area_id {
                args.push(text(id));
            }
            match (followed_only, area_id) {
                (false, None) => threads!(cursor, "workspace_threads t WHERE 1"),
                (false, Some(_)) => threads!(cursor, "workspace_threads t WHERE t.area_id=?5"),
                (true, None) => threads!(
                    cursor,
                    "workspace_thread_members m CROSS JOIN workspace_threads t ON t.thread_id=m.thread_id WHERE m.actor_identity_id=?4 AND m.left_at IS NULL"
                ),
                (true, Some(_)) => threads!(
                    cursor,
                    "workspace_thread_members m CROSS JOIN workspace_threads t ON t.thread_id=m.thread_id WHERE m.actor_identity_id=?4 AND m.left_at IS NULL AND t.area_id=?5"
                ),
            }
        }
        Q::ThreadMembers {
            thread_id,
            include_left,
        } => {
            args.push(text(thread_id));
            if *include_left {
                single_kind!(
                    cursor,
                    "threadMember",
                    member,
                    "thread_member_id",
                    "workspace_thread_members WHERE thread_id=?4"
                )
            } else {
                single_kind!(
                    cursor,
                    "threadMember",
                    member,
                    "thread_member_id",
                    "workspace_thread_members WHERE thread_id=?4 AND left_at IS NULL"
                )
            }
        }
        Q::Posts { scope } => post_sql(cursor, scope, None, args),
        Q::SearchPosts { scope, text } => post_sql(cursor, scope, Some(text), args),
        Q::Deliverables { project_id } => {
            args.push(text(project_id));
            ordered_page!(
                cursor,
                "SELECT 'deliverable',deliverable_id,created_position FROM workspace_deliverables WHERE project_id=?4",
                "created_position",
                concat!(
                    project_rows!(deliverable),
                    " WHERE d.deliverable_id IN (SELECT id FROM selected) UNION ALL ",
                    project_rows!(dependency),
                    " WHERE e.blocked_deliverable_id IN (SELECT id FROM selected) UNION ALL ",
                    project_rows!(issue),
                    " WHERE i.deliverable_id IN (SELECT id FROM selected)"
                )
            )
        }
        Q::Issues { deliverable_id } => {
            args.push(text(deliverable_id));
            single_kind!(
                cursor,
                "issue",
                issue,
                "issue_id",
                "workspace_issues WHERE deliverable_id=?4"
            )
        }
        Q::ProjectIssues { project_id } => {
            args.push(text(project_id));
            ordered_page!(
                cursor,
                "SELECT 'issue',i.issue_id,i.created_position FROM workspace_deliverables d CROSS JOIN workspace_issues i ON i.deliverable_id=d.deliverable_id WHERE d.project_id=?4",
                "i.created_position",
                concat!(
                    project_rows!(issue),
                    " WHERE i.issue_id IN (SELECT id FROM selected) UNION ALL ",
                    project_rows!(deliverable),
                    " WHERE d.deliverable_id IN (SELECT deliverable_id FROM workspace_issues WHERE issue_id IN (SELECT id FROM selected))"
                )
            )
        }
        Q::ProjectRoles {
            project_id,
            include_ended,
        } => {
            args.push(text(project_id));
            if *include_ended {
                single_kind!(
                    cursor,
                    "projectRole",
                    projectRole,
                    "project_role_id",
                    "workspace_project_roles WHERE project_id=?4"
                )
            } else {
                single_kind!(
                    cursor,
                    "projectRole",
                    projectRole,
                    "project_role_id",
                    "workspace_project_roles WHERE project_id=?4 AND ended_at IS NULL"
                )
            }
        }
        Q::DeliverableRoles {
            deliverable_id,
            include_ended,
        } => {
            args.push(text(deliverable_id));
            if *include_ended {
                single_kind!(
                    cursor,
                    "deliverableRole",
                    deliverableRole,
                    "deliverable_role_id",
                    "workspace_deliverable_roles WHERE deliverable_id=?4"
                )
            } else {
                single_kind!(
                    cursor,
                    "deliverableRole",
                    deliverableRole,
                    "deliverable_role_id",
                    "workspace_deliverable_roles WHERE deliverable_id=?4 AND ended_at IS NULL"
                )
            }
        }
        Q::WorkLog { project_id, tags } => {
            args.push(text(project_id));
            if tags.is_empty() {
                single_kind!(
                    cursor,
                    "workLogEntry",
                    entry,
                    "entry_id",
                    "workspace_work_log_entries WHERE project_id=?4"
                )
            } else {
                args.push(text(
                    serde_json::to_string(tags).map_err(|_| corrupt("work log tags"))?,
                ));
                single_kind!(
                    cursor,
                    "workLogEntry",
                    entry,
                    "entry_id",
                    "workspace_work_log_entries e WHERE e.project_id=?4 AND NOT EXISTS (SELECT 1 FROM json_each(?5) wanted WHERE NOT EXISTS (SELECT 1 FROM workspace_work_log_tags g WHERE g.entry_id=e.entry_id AND g.tag=CAST(wanted.value AS TEXT)))"
                )
            }
        }
        Q::Backlog { area_id } => {
            args.push(text(area_id));
            single_kind!(
                cursor,
                "backlogItem",
                backlog,
                "item_id",
                "workspace_backlog_items WHERE area_id=?4"
            )
        }
        Q::ReferencesTo { item } | Q::ReferencesFrom { item } | Q::Links { item } => {
            let (kind, id) = item.kind_and_id();
            args.extend([text(kind), text(id)]);
            if matches!(query, Q::Links { .. }) {
                single_kind!(
                    cursor,
                    "link",
                    link,
                    "link_id",
                    "workspace_links WHERE source_kind=?4 AND source_id=?5"
                )
            } else if matches!(query, Q::ReferencesTo { .. }) {
                single_kind!(
                    cursor,
                    "reference",
                    reference,
                    "reference_id",
                    "workspace_item_references WHERE target_kind=?4 AND target_id=?5"
                )
            } else {
                single_kind!(
                    cursor,
                    "reference",
                    reference,
                    "reference_id",
                    "workspace_item_references WHERE source_kind=?4 AND source_id=?5"
                )
            }
        }
        Q::SearchItems {
            text,
            item_kind,
            include_archived,
        } => {
            args.push(super::escape_like_pattern(text));
            search_queries::items_sql(cursor, *item_kind, *include_archived)
        }
        Q::Workspaces { .. } | Q::SearchWorkspaces { .. } | Q::MessageStatus { .. } => {
            return Err(corrupt("directory operation reached workspace view query"));
        }
    };
    Ok(sql)
}
