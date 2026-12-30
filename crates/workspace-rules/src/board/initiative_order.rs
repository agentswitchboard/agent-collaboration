use crate::statement_plans::{WriteContext, exact, not_found, text};
use central_storage::{GuardedStatement, SafeInteger, SqlValue};
use std::collections::BTreeMap;
use workspace_model::{
    Blocker, BlockerStatus, Initiative, InitiativeProjectId, ItemRef, Project, ProjectId,
    RefusalReason, WorkStatus,
};

fn invalid_projects() -> RefusalReason {
    RefusalReason::InvalidInput {
        field: "projectIds".into(),
    }
}

fn ordinal(index: usize) -> Result<SqlValue, RefusalReason> {
    let value = i64::try_from(index)
        .ok()
        .and_then(|n| n.checked_add(1))
        .and_then(|n| SafeInteger::new(n).ok())
        .ok_or_else(invalid_projects)?;
    Ok(SqlValue::Integer(value))
}

pub(super) fn replace_projects(
    context: &WriteContext,
    initiative: &Initiative,
    requested: &[ProjectId],
    projects: &[Project],
    new_ids: &[InitiativeProjectId],
) -> Result<Vec<GuardedStatement>, RefusalReason> {
    let available: BTreeMap<_, _> = projects
        .iter()
        .map(|project| (&project.project_id, project))
        .collect();
    let mut positions = BTreeMap::new();
    for (index, id) in requested.iter().enumerate() {
        if positions.insert(id, index).is_some() {
            return Err(invalid_projects());
        }
        let project = available
            .get(id)
            .ok_or_else(|| not_found(ItemRef::Project(id.clone())))?;
        if initiative.status == WorkStatus::Closed && project.status != WorkStatus::Closed {
            return Err(RefusalReason::ParentClosed {
                parent: Blocker {
                    item: ItemRef::Initiative(initiative.initiative_id.clone()),
                    title: initiative.name.as_str().to_owned(),
                    status: BlockerStatus::Work(initiative.status),
                },
            });
        }
    }

    let mut statements = Vec::new();
    let mut moved = Vec::new();
    let initiative_id = &initiative.initiative_id;
    let now = || text(context.now.to_rfc3339());
    for (index, id) in initiative.project_ids.iter().enumerate() {
        match positions.remove(id) {
            None => statements.push(exact(
                "DELETE FROM workspace_initiative_projects WHERE initiative_id=? AND project_id=? AND ordinal=?",
                vec![text(initiative_id), text(id), ordinal(index)?],
            )),
            Some(destination) if destination != index => {
                // Vacate every changed slot before filling any, so swaps preserve
                // both row identities and the unique ordinal index in one batch.
                statements.push(exact(
                    "UPDATE workspace_initiative_projects SET ordinal=-ordinal WHERE initiative_id=? AND project_id=? AND ordinal=?",
                    vec![text(initiative_id), text(id), ordinal(index)?],
                ));
                moved.push(exact(
                    "UPDATE workspace_initiative_projects SET ordinal=?,updated_at=? WHERE initiative_id=? AND project_id=? AND ordinal=-?",
                    vec![ordinal(destination)?,now(),text(initiative_id),text(id),ordinal(index)?],
                ));
            }
            Some(_) => {}
        }
    }
    statements.extend(moved);
    let mut new_ids = new_ids.iter();
    for (index, id) in requested.iter().enumerate() {
        if positions.contains_key(id) {
            let key = new_ids.next().ok_or_else(|| RefusalReason::InvalidInput {
                field: "initiativeProjectIds".into(),
            })?;
            statements.push(exact(
                "INSERT INTO workspace_initiative_projects (initiative_project_id,initiative_id,project_id,ordinal,created_at,updated_at) VALUES (?,?,?,?,?,?)",
                vec![text(key),text(initiative_id),text(id),ordinal(index)?,now(),now()],
            ));
        }
    }
    Ok(statements)
}

#[cfg(test)]
#[path = "initiative_order_test.rs"]
mod tests;
