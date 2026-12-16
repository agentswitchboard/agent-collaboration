//! A project's work log: an entry is added, and may supersede an earlier entry of the same
//! project in the same step. Entries are never edited or redacted.
use crate::statement_plans::{
    CallerKind, RulePlan, WriteContext, change_metadata, exact, not_found, plan, text,
};
use crate::work_log_entry_machine::{
    WorkLogEntryEffect, WorkLogEntryEvent, WorkLogEntryMachine, WorkLogEntryRefusal,
    WorkLogEntryState,
};
use central_storage::SqlValue;
use state_machine_core::{StateMachine, TransitionError};
use workspace_model::{
    Deliverable, DeliverableId, ItemRef, Project, ProjectId, RefusalReason, RuleAnswer,
    WorkLogCategory, WorkLogCommand, WorkLogEntry, WorkLogEntryId, WorkLogTagId,
};

/// What the rule reads: the project, and the entry and deliverable the command names.
pub struct WorkLogReads<'a> {
    pub project: Option<&'a Project>,
    pub superseded: Option<&'a WorkLogEntry>,
    pub deliverable: Option<&'a Deliverable>,
    pub tag_ids: &'a [WorkLogTagId],
}

pub fn change_work_log(
    context: &WriteContext,
    command: &WorkLogCommand,
    reads: WorkLogReads<'_>,
) -> Result<RulePlan, RefusalReason> {
    let WorkLogCommand::Add {
        entry_id,
        project_id,
        body,
        tags,
        category,
        supersedes,
        deliverable_id,
    } = command;
    reads
        .project
        .filter(|row| row.project_id == *project_id)
        .ok_or_else(|| not_found(ItemRef::Project(project_id.clone())))?;
    // An owner decision is the owner's own word: only a signed-in person records one.
    if *category == WorkLogCategory::DecisionOwner && context.caller != CallerKind::Person {
        return Err(RefusalReason::OwnerDecisionNeedsPerson);
    }
    if tags.len() != reads.tag_ids.len() {
        return Err(RefusalReason::InvalidInput {
            field: "tagIds".to_owned(),
        });
    }
    if let Some(deliverable_id) = deliverable_id {
        in_project_deliverable(reads.deliverable, deliverable_id, project_id)?;
    }
    let now = || text(context.now.to_rfc3339());
    let mut statements = vec![exact(
        "INSERT INTO workspace_work_log_entries (entry_id,project_id,author,body,category,status,superseded_by_entry_id,deliverable_id,created_at,updated_at,created_position) VALUES (?,?,?,?,?,'current',NULL,?,?,?,(SELECT COALESCE(MAX(position),0)+1 FROM workspace_changes))",
        vec![
            text(entry_id),
            text(project_id),
            text(&context.actor),
            text(body.as_str()),
            text(category.as_str()),
            deliverable_id.as_ref().map_or(SqlValue::Null, text),
            now(),
            now(),
        ],
    )];
    if let Some(superseded_id) = supersedes {
        let superseded = in_project_entry(reads.superseded, superseded_id, project_id)?;
        let state = WorkLogEntryState::of(superseded.category, &superseded.standing);
        let (_, effects) = WorkLogEntryMachine::transition(
            &state,
            WorkLogEntryEvent::SupersededBy {
                category: *category,
            },
        )
        .map_err(|error| supersede_refusal(&error, superseded_id))?;
        for effect in effects {
            match effect {
                // Guarded on the stored state, so a concurrent supersede cannot land twice.
                WorkLogEntryEffect::MarkSuperseded => statements.push(exact(
                    "UPDATE workspace_work_log_entries SET status='superseded',superseded_by_entry_id=?,updated_at=? WHERE entry_id=? AND status='current'",
                    vec![text(entry_id), now(), text(superseded_id)],
                )),
            }
        }
    }
    for (tag, id) in tags.iter().zip(reads.tag_ids) {
        statements.push(exact("INSERT INTO workspace_work_log_tags (work_log_tag_id,entry_id,tag,created_at,updated_at) VALUES (?,?,?,?,?)",vec![text(id),text(entry_id),text(tag.as_str()),now(),now()]));
    }
    let item = ItemRef::WorkLogEntry(entry_id.clone());
    Ok(change_metadata(
        plan(
            context,
            item.clone(),
            "created",
            statements,
            RuleAnswer::Created { item },
        ),
        None,
        Some(project_id),
        None,
        None,
    ))
}

fn in_project_deliverable<'a>(
    deliverable: Option<&'a Deliverable>,
    deliverable_id: &DeliverableId,
    project_id: &ProjectId,
) -> Result<&'a Deliverable, RefusalReason> {
    let deliverable = deliverable
        .filter(|row| row.deliverable_id == *deliverable_id)
        .ok_or_else(|| not_found(ItemRef::Deliverable(deliverable_id.clone())))?;
    if deliverable.project_id == *project_id {
        Ok(deliverable)
    } else {
        Err(RefusalReason::OutsideProject {
            item: ItemRef::Deliverable(deliverable_id.clone()),
            project_id: project_id.clone(),
        })
    }
}

fn in_project_entry<'a>(
    entry: Option<&'a WorkLogEntry>,
    entry_id: &WorkLogEntryId,
    project_id: &ProjectId,
) -> Result<&'a WorkLogEntry, RefusalReason> {
    let entry = entry
        .filter(|row| row.entry_id == *entry_id)
        .ok_or_else(|| not_found(ItemRef::WorkLogEntry(entry_id.clone())))?;
    if entry.project_id == *project_id {
        Ok(entry)
    } else {
        Err(RefusalReason::OutsideProject {
            item: ItemRef::WorkLogEntry(entry_id.clone()),
            project_id: project_id.clone(),
        })
    }
}

fn supersede_refusal(
    error: &TransitionError<WorkLogEntryRefusal>,
    entry_id: &WorkLogEntryId,
) -> RefusalReason {
    match error {
        TransitionError::Domain(WorkLogEntryRefusal::OwnerDecisionSupersededOnlyByOwner) => {
            RefusalReason::OwnerDecisionSupersededOnlyByOwner {
                entry_id: entry_id.clone(),
            }
        }
        TransitionError::Domain(WorkLogEntryRefusal::AlreadySuperseded)
        | TransitionError::NotAllowed { .. }
        | TransitionError::Stale => RefusalReason::WorkLogEntryAlreadySuperseded {
            entry_id: entry_id.clone(),
        },
    }
}

#[cfg(test)]
#[path = "work_log_rules_test.rs"]
mod tests;
