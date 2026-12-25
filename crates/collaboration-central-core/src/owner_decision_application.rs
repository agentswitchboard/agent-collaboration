//! Retain Session proposals in Central and commit their one Person decision in Workspace.

use central_link_protocol::owner_decision_rpc::{OwnerDecisionReply, OwnerDecisionRequest};
use central_storage::{
    AlarmUpdate, BatchOutcome, ReadOutcome, SqlValue, Statement, StatementBatch, StoreFailure,
};
use fleet_runtime_ports::{
    CentralStore, WorkspaceStores,
    guarded_statements::{exact, text},
    stored_values::{json, string},
    workspace_decode_error::corrupt,
};
use fleet_workspace_access::workspace_row_codec::WorkspaceRows;
use workspace_ids::{CentralSessionId, PersonId};
use workspace_model::{
    ActorIdentityId, Caller, Identity, ItemRef, RefusalReason, RequestId, Timestamp,
    WorkLogCategory, WorkLogCommand, WorkLogEntry, WorkLogEntryId, WorkLogStanding,
    WorkspaceAnswer, WorkspaceId, WorkspaceReply, WorkspaceResult,
    owner_decision::{OwnerDecisionDraft, OwnerDecisionProposal},
};

use crate::{
    ApplyingRequestFailure, WorkspaceCaller, WorkspaceRuntime,
    applying_request_failure::applying_refusal,
    central_statement_values::applied,
    workspace_collaboration_store::read_session_home_workspace,
    workspace_request_reply::{reply, store_result},
};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(crate) async fn propose_owner_decision(
        &self,
        caller: &WorkspaceCaller,
        workspace: &WorkspaceId,
        request_id: &RequestId,
        draft: &OwnerDecisionDraft,
    ) -> Result<WorkspaceReply, ApplyingRequestFailure> {
        let _workspace_turn = self.execution.workspace_turns().take(workspace).await;
        let _central_turn = self.execution.take_central_turn().await;
        let Caller::Session(session) = caller.caller() else {
            return Ok(proposal_refused(RefusalReason::InvalidInput {
                field: "caller".into(),
            }));
        };
        let checked = match self.authenticate_request_session(caller).await? {
            Ok(Some(checked)) => checked,
            Ok(None) => return Ok(proposal_refused(RefusalReason::NoSessionSecret)),
            Err(reason) => return Ok(proposal_refused(reason)),
        };
        let store = self.execution.statement_host();
        if read_session_home_workspace(store, session).await?.as_ref() != Some(workspace) {
            return Ok(proposal_refused(RefusalReason::WorkspaceNotAllowed));
        }
        if let Err(refusal) = self
            .access()
            .admit_workspace(
                self,
                caller.caller(),
                caller.connection().attachment_ref(),
                Some(workspace),
            )
            .await?
        {
            return applying_refusal(refusal, proposal_refused);
        }

        let proposer: CentralSessionId = checked
            .actor
            .as_str()
            .parse()
            .map_err(|_| corrupt("approval_owner_decision_proposals.proposer_session_id"))?;
        let existing = store
            .read(Statement {
                sql: concat!(
                    "SELECT entry_id, proposer_session_id, workspace_id, draft_json ",
                    "FROM approval_owner_decision_proposals WHERE request_id = ?1"
                ),
                args: vec![text(request_id)],
            })
            .await?;
        if let Some((existing_proposer, existing_proposal)) = decode_proposal(&existing)? {
            if existing_proposer != proposer
                || &existing_proposal.workspace_id != workspace
                || &existing_proposal.draft != draft
            {
                return Ok(proposal_refused(RefusalReason::RequestIdReused));
            }
            self.confirm_request_session(checked.confirmation).await?;
            return Ok(proposal_answer(existing_proposal.entry_id));
        }

        let sampled = self.execution.now()?;
        let cutoff = fleet_runtime::workspace_request_log::strict_cutoff(sampled).to_rfc3339();
        let prior_workspace_write = self
            .execution
            .read_workspace(
                workspace,
                fleet_runtime::workspace_request_log::lookup_workspace_request(request_id, &cutoff),
            )
            .await?;
        if !prior_workspace_write.rows.is_empty() {
            return Ok(proposal_refused(RefusalReason::RequestIdReused));
        }
        let rows = self
            .owner_decision_workspace_rows(workspace, &checked.actor, draft, None)
            .await?;
        if !rows
            .projects
            .iter()
            .any(|project| project.project_id == draft.project_id)
        {
            return Ok(reply(WorkspaceResult::NotFound {
                workspace_id: workspace.clone(),
                item: ItemRef::Project(draft.project_id.clone()),
            }));
        }
        let entry_id: WorkLogEntryId = self.execution.mint()?;
        let now = sampled.to_rfc3339();
        let draft_json = serde_json::to_string(draft)
            .map_err(|_| corrupt("approval_owner_decision_proposals.draft_json"))?;
        let retain = exact(
            "INSERT INTO approval_owner_decision_proposals
               (entry_id, request_id, proposer_session_id, workspace_id, draft_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            vec![text(&entry_id), text(request_id), text(&proposer), text(workspace), text(draft_json), text(now)],
        );
        let outcome = store
            .run_batch(StatementBatch {
                statements: checked.confirmation.into_iter().chain([retain]).collect(),
                alarm: AlarmUpdate::Unchanged,
            })
            .await;
        Ok(match store_result(outcome)? {
            Some(result) => reply(result),
            None => proposal_answer(entry_id),
        })
    }

    /// Share the Workspace request-ID namespace with existing write/status services.
    pub(crate) async fn owner_decision_for_workspace_request(
        &self,
        workspace: &WorkspaceId,
        request_id: &RequestId,
    ) -> Result<Option<(CentralSessionId, WorkLogEntryId)>, StoreFailure> {
        let rows = self
            .execution
            .statement_host()
            .read(Statement {
                sql: "SELECT proposer_session_id, entry_id FROM approval_owner_decision_proposals
                  WHERE request_id = ?1 AND workspace_id = ?2",
                args: vec![text(request_id), text(workspace)],
            })
            .await?;
        match rows.rows.as_slice() {
            [] => Ok(None),
            [row] => Ok(Some((
                string(&rows, row, "proposer_session_id")?
                    .parse()
                    .map_err(|_| {
                        corrupt("approval_owner_decision_proposals.proposer_session_id")
                    })?,
                string(&rows, row, "entry_id")?
                    .parse()
                    .map_err(|_| corrupt("approval_owner_decision_proposals.entry_id"))?,
            ))),
            _ => Err(corrupt("approval_owner_decision_proposals.request_id")),
        }
    }

    pub(super) async fn read_owner_decision_proposal(
        &self,
        entry_id: &WorkLogEntryId,
    ) -> Result<Option<(CentralSessionId, OwnerDecisionProposal)>, StoreFailure> {
        let rows = self
            .execution
            .statement_host()
            .read(Statement {
                sql: concat!(
                    "SELECT entry_id, proposer_session_id, workspace_id, draft_json ",
                    "FROM approval_owner_decision_proposals WHERE entry_id = ?1"
                ),
                args: vec![text(entry_id)],
            })
            .await?;
        decode_proposal(&rows)
    }

    pub(super) async fn owner_decision_workspace(
        &self,
        entry_id: &WorkLogEntryId,
    ) -> Result<Option<WorkspaceId>, StoreFailure> {
        let rows = self.execution.statement_host().read(Statement {
            sql: "SELECT workspace_id FROM approval_owner_decision_proposals WHERE entry_id = ?1",
            args: vec![text(entry_id)],
        }).await?;
        match rows.rows.as_slice() {
            [] => Ok(None),
            [row] => string(&rows, row, "workspace_id")?
                .parse()
                .map(Some)
                .map_err(|_| corrupt("approval_owner_decision_proposals.workspace_id")),
            _ => Err(corrupt("approval_owner_decision_proposals.entry_id")),
        }
    }

    /// The caller holds the Workspace turn and current Person's organization turn.
    pub(super) async fn apply_owner_decision_held(
        &self,
        proposer: CentralSessionId,
        proposal: OwnerDecisionProposal,
        request: &OwnerDecisionRequest,
        person: &PersonId,
    ) -> Result<OwnerDecisionReply, StoreFailure> {
        let OwnerDecisionProposal {
            entry_id,
            workspace_id,
            draft,
        } = &proposal;
        let proposer: ActorIdentityId = proposer
            .as_str()
            .parse()
            .map_err(|_| corrupt("approval_owner_decision_proposals.proposer_session_id"))?;
        let rows = self
            .owner_decision_workspace_rows(workspace_id, &proposer, draft, Some(entry_id))
            .await?;

        if let Some(entry) = rows
            .entries
            .iter()
            .find(|entry| &entry.entry_id == entry_id)
        {
            let author_matches = if matches!(request, OwnerDecisionRequest::Read { .. }) {
                // A lost binding cannot hide a recorded draft. A known non-person
                // still contradicts it, even if the session's title is unreadable.
                let authors = self
                    .execution
                    .statement_host()
                    .read(Statement {
                        sql: "SELECT actor_kind FROM actor_identities WHERE actor_id = ?1",
                        args: vec![text(&entry.author)],
                    })
                    .await?;
                match authors.rows.as_slice() {
                    [] => true,
                    [row] if string(&authors, row, "actor_kind")? == "person" => true,
                    _ => return Err(corrupt("owner decision work-log author")),
                }
            } else {
                let Some(Identity::Person { person_id }) =
                    self.access().read_actor_identity(&entry.author).await?
                else {
                    return Err(corrupt("owner decision work-log author"));
                };
                &person_id == person
            };
            return Ok(
                if matches_recorded_draft(&rows, entry, &proposal) && author_matches {
                    OwnerDecisionReply::Recorded {
                        entry_id: entry_id.clone(),
                    }
                } else {
                    OwnerDecisionReply::Conflict {}
                },
            );
        }
        if matches!(request, OwnerDecisionRequest::Read { .. }) {
            return Ok(OwnerDecisionReply::Pending { proposal });
        }
        if !self.active_owner_decision_workspace(workspace_id).await? {
            return Ok(OwnerDecisionReply::Refused {
                reason: RefusalReason::WorkspaceNotAllowed,
            });
        }

        let now = self.execution.now()?;
        let actor = self.plan_verified_person_actor(person, now).await?;
        let plan = match self.plan_owner_decision_work_log(&proposal, &rows, actor.actor, now)? {
            Ok(plan) => plan,
            Err(reason) => return Ok(OwnerDecisionReply::Refused { reason }),
        };
        if !actor.statements.is_empty() {
            applied(
                self.execution
                    .statement_host()
                    .run_batch(StatementBatch {
                        statements: actor.statements,
                        alarm: AlarmUpdate::Unchanged,
                    })
                    .await?,
            )?;
        }
        self.preset_workspace_drain_held(workspace_id, now, None)
            .await?;
        match self
            .execution
            .batch_workspace(workspace_id, plan.batch)
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(OwnerDecisionReply::Recorded {
                entry_id: entry_id.clone(),
            }),
            BatchOutcome::GuardFailed { .. } | BatchOutcome::ConstraintViolated { .. } => {
                Ok(OwnerDecisionReply::Conflict {})
            }
            BatchOutcome::StatementRejected { .. } => Err(StoreFailure::Unavailable),
        }
    }

    async fn active_owner_decision_workspace(
        &self,
        workspace: &WorkspaceId,
    ) -> Result<bool, StoreFailure> {
        let rows = self
            .execution
            .statement_host()
            .read(Statement {
                sql: "SELECT state FROM directory_workspaces WHERE workspace_id = ?1",
                args: vec![text(workspace)],
            })
            .await?;
        match rows.rows.as_slice() {
            [] => Ok(false),
            [row] => match string(&rows, row, "state")? {
                "active" => Ok(true),
                "archived" => Ok(false),
                _ => Err(corrupt("directory_workspaces.state")),
            },
            _ => Err(corrupt("directory_workspaces.workspace_id")),
        }
    }

    async fn owner_decision_workspace_rows(
        &self,
        workspace: &WorkspaceId,
        actor: &ActorIdentityId,
        draft: &OwnerDecisionDraft,
        entry_id: Option<&WorkLogEntryId>,
    ) -> Result<WorkspaceRows, StoreFailure> {
        let targets = serde_json::json!({
            "entryId": entry_id,
            "supersedes": draft.supersedes,
            "deliverable": draft.deliverable_id,
        });
        WorkspaceRows::decode(
            self.execution
                .read_workspace(
                    workspace,
                    Statement {
                        sql: include_str!("workspace_sql/work_log.sql"),
                        args: vec![
                            text(workspace),
                            text(&draft.project_id),
                            SqlValue::Text(targets.to_string()),
                            text(actor),
                        ],
                    },
                )
                .await?,
        )
    }

    fn plan_owner_decision_work_log(
        &self,
        proposal: &OwnerDecisionProposal,
        rows: &WorkspaceRows,
        actor: ActorIdentityId,
        now: Timestamp,
    ) -> Result<Result<workspace_rules::RulePlan, RefusalReason>, StoreFailure> {
        let draft = &proposal.draft;
        let context = workspace_rules::WriteContext {
            workspace_id: proposal.workspace_id.clone(),
            actor,
            caller: workspace_rules::CallerKind::Person,
            change_id: self.execution.mint()?,
            now,
        };
        let command = WorkLogCommand::Add {
            entry_id: proposal.entry_id.clone(),
            project_id: draft.project_id.clone(),
            body: draft.body.clone(),
            tags: draft.tags.clone(),
            category: WorkLogCategory::DecisionOwner,
            supersedes: draft.supersedes.clone(),
            deliverable_id: draft.deliverable_id.clone(),
        };
        let tag_ids = draft
            .tags
            .iter()
            .map(|_| self.execution.mint())
            .collect::<Result<Vec<_>, _>>()?;
        Ok(workspace_rules::change_work_log(
            &context,
            &command,
            workspace_rules::WorkLogReads {
                project: rows
                    .projects
                    .iter()
                    .find(|project| project.project_id == draft.project_id),
                superseded: draft
                    .supersedes
                    .as_ref()
                    .and_then(|id| rows.entries.iter().find(|entry| &entry.entry_id == id)),
                deliverable: draft.deliverable_id.as_ref().and_then(|id| {
                    rows.deliverables
                        .iter()
                        .find(|entry| &entry.deliverable_id == id)
                }),
                tag_ids: &tag_ids,
            },
        ))
    }
}

fn matches_recorded_draft(
    rows: &WorkspaceRows,
    entry: &WorkLogEntry,
    proposal: &OwnerDecisionProposal,
) -> bool {
    let draft = &proposal.draft;
    entry.category == WorkLogCategory::DecisionOwner
        && entry.project_id == draft.project_id
        && entry.body == draft.body
        && entry.tags == draft.tags
        && entry.deliverable_id == draft.deliverable_id
        && draft.supersedes.as_ref().is_none_or(|id| {
            rows.entries.iter().any(|previous| {
                &previous.entry_id == id
                    && previous.project_id == draft.project_id
                    && previous.standing
                        == (WorkLogStanding::Superseded {
                            by: entry.entry_id.clone(),
                        })
            })
        })
}

fn decode_proposal(
    rows: &ReadOutcome,
) -> Result<Option<(CentralSessionId, OwnerDecisionProposal)>, StoreFailure> {
    let row = match rows.rows.as_slice() {
        [] => return Ok(None),
        [row] => row,
        _ => return Err(corrupt("approval_owner_decision_proposals.uniqueness")),
    };
    Ok(Some((
        string(rows, row, "proposer_session_id")?
            .parse()
            .map_err(|_| corrupt("approval_owner_decision_proposals.proposer_session_id"))?,
        OwnerDecisionProposal {
            entry_id: string(rows, row, "entry_id")?
                .parse()
                .map_err(|_| corrupt("approval_owner_decision_proposals.entry_id"))?,
            workspace_id: string(rows, row, "workspace_id")?
                .parse()
                .map_err(|_| corrupt("approval_owner_decision_proposals.workspace_id"))?,
            draft: json(
                string(rows, row, "draft_json")?,
                "approval_owner_decision_proposals.draft_json",
            )?,
        },
    )))
}

fn proposal_refused(reason: RefusalReason) -> WorkspaceReply {
    reply(WorkspaceResult::Refused(reason))
}

fn proposal_answer(entry_id: WorkLogEntryId) -> WorkspaceReply {
    reply(WorkspaceResult::Done(
        WorkspaceAnswer::OwnerDecisionProposed { entry_id },
    ))
}
