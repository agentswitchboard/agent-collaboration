//! Each view selects its page before loading related rows. Projections share the
//! row codec across point reads, pages and inboxes. Only bound data varies at runtime.
use central_storage::{SafeInteger, SqlValue, Statement, StoreFailure};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_model::{ActorIdentityId, ChangePosition, WorkspaceId, WorkspaceOperation};

macro_rules! project_rows {
    (area) => { r#"SELECT 'area' AS row_kind,json_object('areaId',a.area_id,'workspaceId',?1,'name',a.name,'description',a.description,'state',a.state) AS payload FROM workspace_areas a"# };
    (project) => { r#"SELECT 'project' AS row_kind,json_object('projectId',p.project_id,'areaId',p.area_id,'title',p.title,'description',p.description,'status',p.status,'lead',(SELECT holder FROM workspace_project_roles r WHERE r.project_id=p.project_id AND r.role='lead' AND r.ended_at IS NULL)) AS payload FROM workspace_projects p"# };
    (initiative) => { r#"SELECT 'initiative' AS row_kind,json_object('initiativeId',n.initiative_id,'name',n.name,'description',n.description,'status',n.status,'projectIds',json((SELECT json_group_array(project_id) FROM (SELECT project_id FROM workspace_initiative_projects WHERE initiative_id=n.initiative_id ORDER BY ordinal)))) AS payload FROM workspace_initiatives n"# };
    (deliverable) => { r#"SELECT 'deliverable' AS row_kind,json_object('deliverableId',d.deliverable_id,'projectId',d.project_id,'title',d.title,'status',d.status) AS payload FROM workspace_deliverables d"# };
    (dependency) => { r#"SELECT 'dependency' AS row_kind,json_object('dependencyId',e.dependency_id,'blocking',e.blocking_deliverable_id,'blocked',e.blocked_deliverable_id) AS payload FROM workspace_deliverable_dependencies e"# };
    (issue) => { r#"SELECT 'issue' AS row_kind,json_object('issueId',i.issue_id,'deliverableId',i.deliverable_id,'title',i.title,'status',i.status) AS payload FROM workspace_issues i"# };
    (thread) => { r#"SELECT 'thread' AS row_kind,json_object('threadId',t.thread_id,'areaId',t.area_id,'title',t.title,'creator',t.creator,'state',t.state) AS payload FROM workspace_threads t"# };
    (member) => { r#"SELECT 'member' AS row_kind,json_object('threadMemberId',m.thread_member_id,'threadId',m.thread_id,'actorIdentityId',m.actor_identity_id,'role',m.member_role,'notifications',CASE m.notifications WHEN 1 THEN 'on' WHEN 0 THEN 'off' ELSE NULL END,'state',json(CASE WHEN m.left_at IS NULL THEN '{"kind":"joined"}' ELSE json_object('kind','left','at',m.left_at) END)) AS payload FROM workspace_thread_members m"# };
    (projectRole) => { r#"SELECT 'projectRole' AS row_kind,json_object('projectRoleId',r.project_role_id,'projectId',r.project_id,'role',r.role,'holder',r.holder,'grantedAt',r.granted_at,'state',json(CASE WHEN r.ended_at IS NULL THEN '{"kind":"active"}' ELSE json_object('kind','ended','at',r.ended_at) END)) AS payload FROM workspace_project_roles r"# };
    (deliverableRole) => { r#"SELECT 'deliverableRole' AS row_kind,json_object('deliverableRoleId',r.deliverable_role_id,'deliverableId',r.deliverable_id,'role',r.role,'holder',r.holder,'grantedAt',r.granted_at,'state',json(CASE WHEN r.ended_at IS NULL THEN '{"kind":"active"}' ELSE json_object('kind','ended','at',r.ended_at) END)) AS payload FROM workspace_deliverable_roles r"# };
    (post) => { r#"SELECT 'post' AS row_kind,json_object('postId',p.post_id,'threadId',p.thread_id,'author',p.author,'body',p.body,'addressees',p.addressees) AS payload FROM workspace_posts p"# };
    (entry) => { r#"SELECT 'entry' AS row_kind,json_object('entryId',e.entry_id,'projectId',e.project_id,'author',e.author,'body',CASE WHEN e.text_deleted_at IS NULL AND e.text_deleted_by_person_id IS NULL THEN e.body WHEN e.text_deleted_at IS NOT NULL AND e.text_deleted_by_person_id IS NOT NULL AND e.body='' THEN '[Text permanently deleted by workspace administrator]' ELSE NULL END,'tags',json((SELECT json_group_array(g.tag ORDER BY g.work_log_tag_id) FROM workspace_work_log_tags g WHERE g.entry_id=e.entry_id)),'category',e.category,'standing',json(CASE WHEN e.status='current' AND e.superseded_by_entry_id IS NULL THEN '{"state":"current"}' WHEN e.status='superseded' AND e.superseded_by_entry_id IS NOT NULL THEN json_object('state','superseded','by',e.superseded_by_entry_id) ELSE NULL END),'deliverableId',e.deliverable_id) AS payload FROM workspace_work_log_entries e"# };
    (backlog) => { r#"SELECT 'backlog' AS row_kind,json_object('itemId',b.item_id,'areaId',b.area_id,'title',b.title,'description',b.description,'creator',b.creator,'status',b.status,'closingNote',b.closing_note) AS payload FROM workspace_backlog_items b"# };
    (reference) => { r#"SELECT 'reference' AS row_kind,json_object('referenceId',r.reference_id,'source',json(json_object('kind',r.source_kind,'id',r.source_id)),'target',json(json_object('kind',r.target_kind,'id',r.target_id)),'details',r.details) AS payload FROM workspace_item_references r"# };
    (link) => { r#"SELECT 'link' AS row_kind,json_object('linkId',l.link_id,'source',json(json_object('kind',l.source_kind,'id',l.source_id)),'url',l.url,'title',l.title,'details',l.details) AS payload FROM workspace_links l"# };
    (mark) => { r#"SELECT 'mark' AS row_kind,json_object('readMarkId',m.read_mark_id,'actorIdentityId',m.actor_identity_id,'scope',m.scope,'throughPosition',m.through_position) AS payload FROM workspace_read_marks m"# };
    (change) => { r#"SELECT 'change' AS row_kind,json_object('changeId',unread.change_id,'position',unread.position,'item',json(json_object('kind',unread.item_kind,'id',unread.item_id)),'actor',unread.actor,'changeKind',unread.change_kind,'threadId',unread.thread_id,'projectId',unread.project_id,'subjectActor',unread.subject_actor,'role',unread.role) AS payload FROM inbox_changes unread"# };
    (highWater) => { r#"SELECT 'highWater' AS row_kind,CAST(COALESCE(MAX(position),0) AS TEXT) AS payload FROM workspace_changes"# };
}

// Only the indexed key and the comparison change with page direction.
// ?1 workspace, ?2 cursor, ?3 lookahead, then the query's own filters.
macro_rules! ordered_page {
    ($cursor:expr, $source:expr, $key:literal, $hydrate:expr) => {{
        macro_rules! page {
            ($bound:expr, $order:literal) => {
                concat!(
                    "WITH selected(kind,id,position) AS MATERIALIZED (",
                    $source,
                    $bound,
                    " ORDER BY ",
                    $key,
                    $order,
                    " LIMIT ?3) ",
                    $hydrate,
                    " UNION ALL ",
                    listed_rows!(),
                    " UNION ALL ",
                    project_rows!(highWater)
                )
            };
        }
        use workspace_model::ListOrder::{NewestFirst, OldestFirst};
        match ($cursor.order(), $cursor.position()) {
            (OldestFirst, None) => page!("", " ASC"),
            (NewestFirst, None) => page!("", " DESC"),
            (OldestFirst, Some(_)) => page!(concat!(" AND ", $key, " > ?2"), " ASC"),
            (NewestFirst, Some(_)) => page!(concat!(" AND ", $key, " < ?2"), " DESC"),
        }
    }};
}

macro_rules! listed_rows {
    () => {
        "SELECT 'listed' AS row_kind,json_object('item',json_object('kind',kind,'id',id),'position',position) AS payload FROM selected"
    };
}

mod inbox_queries;
mod list_queries;
mod search_queries;
mod show_queries;

fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}

fn position(value: ChangePosition) -> Result<SqlValue, StoreFailure> {
    let value = i64::try_from(value.get()).map_err(|_| corrupt("position"))?;
    integer(value)
}

fn integer(value: i64) -> Result<SqlValue, StoreFailure> {
    SafeInteger::new(value)
        .map(SqlValue::Integer)
        .map_err(|_| corrupt("workspace view integer"))
}

fn escape_like_pattern(query: &workspace_model::SearchQuery) -> SqlValue {
    let mut pattern = String::from("%");
    for ch in query.as_str().chars() {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    SqlValue::Text(pattern)
}

pub(crate) fn view_statement(
    workspace: &WorkspaceId,
    actor: &ActorIdentityId,
    operation: &WorkspaceOperation,
) -> Result<Statement, StoreFailure> {
    match operation {
        WorkspaceOperation::Show { item } => show_queries::show_statement(workspace, actor, item),
        WorkspaceOperation::List {
            query,
            cursor,
            limit,
        } => {
            let mut args = vec![
                text(workspace),
                cursor
                    .position()
                    .map(position)
                    .transpose()?
                    .unwrap_or(SqlValue::Null),
                integer(i64::from(limit.lookahead()))?,
            ];
            let sql = list_queries::list_sql(query, *cursor, actor, &mut args)?;
            Ok(Statement { sql, args })
        }
        WorkspaceOperation::Inbox {
            after,
            limit,
            thread_id,
        } => {
            let mut args = vec![
                text(workspace),
                position(after.unwrap_or(ChangePosition::ZERO))?,
                integer(i64::from(limit.lookahead()))?,
                text(actor),
            ];
            let sql = if let Some(thread) = thread_id {
                args.push(text(thread));
                inbox_queries::INBOX_THREAD_SQL
            } else {
                inbox_queries::INBOX_WORKSPACE_SQL
            };
            Ok(Statement { sql, args })
        }
        _ => Err(corrupt("directory operation reached workspace view query")),
    }
}

#[cfg(test)]
#[path = "list_queries_test.rs"]
mod plans;
#[cfg(test)]
#[path = "mod_test.rs"]
mod tests;

#[cfg(test)]
#[path = "show_queries_test.rs"]
mod histories;

#[cfg(test)]
#[path = "search_queries_test.rs"]
mod equivalence;

#[cfg(test)]
#[path = "initiative_projects_test.rs"]
mod initiative_projects_test;
