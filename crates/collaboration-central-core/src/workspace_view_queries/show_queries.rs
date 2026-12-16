use super::{ActorIdentityId, Statement, StoreFailure, WorkspaceId, corrupt, text};
use workspace_model::ItemRef;

macro_rules! point_read {
    ($kind:ident, $key:literal) => {
        concat!(
            project_rows!($kind),
            " WHERE ",
            $key,
            " = ?2 UNION ALL ",
            project_rows!(highWater)
        )
    };
}

pub(super) fn show_statement(
    workspace: &WorkspaceId,
    actor: &ActorIdentityId,
    item: &ItemRef,
) -> Result<Statement, StoreFailure> {
    let mut args = vec![text(workspace), text(item.kind_and_id().1)];
    let sql = match item {
        ItemRef::Area(_) => point_read!(area, "a.area_id"),
        ItemRef::Project(_) => point_read!(project, "p.project_id"),
        ItemRef::Initiative(_) => point_read!(initiative, "n.initiative_id"),
        ItemRef::Issue(_) => point_read!(issue, "i.issue_id"),
        ItemRef::Post(_) => point_read!(post, "p.post_id"),
        ItemRef::WorkLogEntry(_) => point_read!(entry, "e.entry_id"),
        ItemRef::BacklogItem(_) => point_read!(backlog, "b.item_id"),
        ItemRef::Reference(_) => point_read!(reference, "r.reference_id"),
        ItemRef::Link(_) => point_read!(link, "l.link_id"),
        ItemRef::ThreadMember(_) => point_read!(member, "m.thread_member_id"),
        ItemRef::ProjectRole(_) => point_read!(projectRole, "r.project_role_id"),
        ItemRef::DeliverableRole(_) => point_read!(deliverableRole, "r.deliverable_role_id"),
        ItemRef::Deliverable(_) => concat!(
            project_rows!(deliverable),
            " WHERE d.deliverable_id = ?2 UNION ALL ",
            "SELECT 'createdPosition',json_object('item',json_object('kind','deliverable','id',deliverable_id),'position',created_position) FROM workspace_deliverables WHERE deliverable_id = ?2 UNION ALL ",
            project_rows!(dependency),
            " WHERE e.blocked_deliverable_id = ?2 UNION ALL ",
            project_rows!(issue),
            " WHERE i.deliverable_id = ?2"
        ),
        ItemRef::Thread(_) => {
            args.push(text(actor));
            concat!(
                project_rows!(thread),
                " WHERE t.thread_id = ?2 UNION ALL ",
                project_rows!(member),
                " WHERE m.thread_id = ?2 AND m.actor_identity_id = ?3 AND m.left_at IS NULL UNION ALL ",
                project_rows!(mark),
                " WHERE m.actor_identity_id = ?3 AND m.scope = json_object('kind','thread','thread_id',?2) UNION ALL ",
                project_rows!(highWater)
            )
        }
        ItemRef::Workspace(_) => {
            return Err(corrupt("directory operation reached workspace view query"));
        }
    };
    Ok(Statement { sql, args })
}
