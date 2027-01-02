//! Replay precedes mutable rule decisions; the durable answer shares the effect batch.

use crate::WorkspaceRuntime;
use crate::workspace_request_reply::{reply, store_result};
use crate::workspace_thread_post_join::ThreadPostJoin;
use crate::{ApplyingRequestFailure, WorkspaceCaller, applying_request_failure::applying_refusal};
use central_link_protocol::ReplyPayload;
use central_storage::{AlarmUpdate, BatchOutcome, StatementBatch, StoreFailure};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_workspace_access::workspace_row_codec::WorkspaceRows;
use workspace_model as m;

fn invalid(field: &str) -> m::WorkspaceReply {
    reply(m::WorkspaceResult::Refused(
        m::RefusalReason::InvalidInput {
            field: field.to_owned(),
        },
    ))
}

async fn refuse_invalid<Host: CentralStore, Stores: WorkspaceStores>(
    runtime: &WorkspaceRuntime<Host, Stores>,
    caller: &WorkspaceCaller,
    field: &str,
) -> Result<m::WorkspaceReply, ApplyingRequestFailure> {
    match runtime.authenticate_request_session(caller).await? {
        Ok(_) => Ok(invalid(field)),
        Err(reason) => Ok(reply(m::WorkspaceResult::Refused(reason))),
    }
}
pub(crate) async fn execute<Host: CentralStore, Stores: WorkspaceStores>(
    runtime: &WorkspaceRuntime<Host, Stores>,
    caller: &WorkspaceCaller,
    request: m::WorkspaceRequest,
    turns: &fleet_runtime::ReplyTurns,
) -> Result<m::WorkspaceReply, ApplyingRequestFailure> {
    if request.operation.is_write() && request.request_id.is_none() {
        return refuse_invalid(runtime, caller, "requestId").await;
    }
    if let m::WorkspaceOperation::ProposeOwnerDecision { draft } = &request.operation {
        let Some(workspace) = request.workspace_id.as_ref() else {
            return refuse_invalid(runtime, caller, "workspaceId").await;
        };
        let request_id = request
            .request_id
            .as_ref()
            .ok_or_else(|| corrupt("request_id"))?;
        return runtime
            .propose_owner_decision(caller, workspace, request_id, draft)
            .await;
    }
    if let m::WorkspaceOperation::List {
        query: m::ListQuery::MessageStatus { message_id },
        ..
    } = &request.operation
    {
        if request.workspace_id.is_some() {
            return refuse_invalid(runtime, caller, "workspaceId").await;
        }
        let result = match runtime.direct_message_status(caller, message_id).await? {
            Ok(status) => m::WorkspaceResult::Done(m::WorkspaceAnswer::MessageStatus { status }),
            Err(refusal) => m::WorkspaceResult::Refused(refusal),
        };
        return Ok(reply(result));
    }
    match crate::workspace_directory_requests::classify(&request) {
        Err(field) => return refuse_invalid(runtime, caller, field).await,
        Ok(Some(directory)) => {
            return crate::workspace_directory_requests::execute(
                runtime, caller, &request, directory,
            )
            .await;
        }
        Ok(None) => {}
    }
    if request.workspace_id.is_none() {
        return refuse_invalid(runtime, caller, "workspaceId").await;
    }
    let identity = match caller.caller() {
        m::Caller::Session(session) => m::Identity::AgentSession {
            session: session.clone(),
        },
        m::Caller::Person { person_id, .. } => m::Identity::Person {
            person_id: person_id.clone(),
        },
    };
    let digest = fleet_runtime::workspace_request_log::digest(&request.operation)?;
    let workspace = request
        .workspace_id
        .as_ref()
        .ok_or_else(|| corrupt("workspace_id"))?;
    let _turn = if request.operation.is_write() {
        Some(
            runtime
                .execution
                .workspace_turns()
                .take(workspace)
                .await
                .before_reply(turns),
        )
    } else {
        None
    };
    // A read answers from one admission and one read; only a write's replay
    // check runs in the central turn.
    let admission_turn = if request.operation.is_write() {
        Some(
            runtime
                .execution
                .take_central_turn()
                .await
                .before_reply(turns),
        )
    } else {
        None
    };
    let checked = match runtime.authenticate_request_session(caller).await? {
        Ok(actor) => actor,
        Err(reason) => return Ok(reply(m::WorkspaceResult::Refused(reason))),
    };
    #[cfg(feature = "test-support")]
    runtime
        .execution
        .test_faults()
        .check_workspace_stage(fleet_runtime::WorkspaceReadStage::Workspace)?;
    if let Err(refusal) = runtime
        .access()
        .admit_workspace(
            runtime,
            caller.caller(),
            caller.connection().attachment_ref(),
            Some(workspace),
        )
        .await?
    {
        return applying_refusal(refusal, |reason| reply(m::WorkspaceResult::Refused(reason)));
    }
    let (actor, confirmation) = match checked {
        Some(session) => (session.actor, session.confirmation),
        None => (runtime.access().resolve_identity(&identity).await?, None),
    };
    let now = runtime.execution.now()?;
    let cutoff = (now - chrono::Duration::hours(24)).to_rfc3339();
    if request.operation.is_write() {
        let request_id = request
            .request_id
            .as_ref()
            .ok_or_else(|| corrupt("request_id"))?;
        if runtime
            .owner_decision_for_workspace_request(workspace, request_id)
            .await?
            .is_some()
        {
            return Ok(reply(m::WorkspaceResult::Refused(
                m::RefusalReason::RequestIdReused,
            )));
        }
        let logged = runtime
            .execution
            .read_workspace(
                workspace,
                fleet_runtime::workspace_request_log::lookup_workspace_request(request_id, &cutoff),
            )
            .await?;
        if let Some(answer) =
            fleet_runtime::workspace_request_log::replay(&logged, &actor, &digest)?
        {
            if !matches!(
                answer,
                m::WorkspaceResult::Refused(m::RefusalReason::RequestIdReused)
            ) {
                runtime.confirm_request_session(confirmation).await?;
            }
            drop(admission_turn);
            if let Err(error) = runtime.drain_after_request(workspace).await {
                return drain_failure(error);
            }
            return enrich(runtime, workspace, answer).await;
        }
    }
    let context = workspace_rules::WriteContext {
        workspace_id: workspace.clone(),
        actor: actor.clone(),
        caller: match caller.caller() {
            m::Caller::Session(_) => workspace_rules::CallerKind::Session,
            m::Caller::Person { .. } => workspace_rules::CallerKind::Person,
        },
        change_id: runtime.execution.mint()?,
        now,
    };
    let outcome = runtime
        .execution
        .read_workspace(
            workspace,
            crate::workspace_read_queries::read_statement(workspace, &actor, &request.operation)?,
        )
        .await?;
    let display = match &request.operation {
        m::WorkspaceOperation::List { query, .. } => match query {
            m::ListQuery::Areas { .. } => Some(fleet_contracts::StoredList::Areas),
            m::ListQuery::Projects { .. } => Some(fleet_contracts::StoredList::Projects),
            m::ListQuery::Threads { .. } => Some(fleet_contracts::StoredList::Threads),
            m::ListQuery::Posts { .. } | m::ListQuery::SearchPosts { .. } => {
                Some(fleet_contracts::StoredList::Posts)
            }
            m::ListQuery::WorkLog { .. } => Some(fleet_contracts::StoredList::WorkLog),
            m::ListQuery::Initiatives
            | m::ListQuery::Deliverables { .. }
            | m::ListQuery::Issues { .. }
            | m::ListQuery::ProjectIssues { .. }
            | m::ListQuery::ProjectRoles { .. }
            | m::ListQuery::DeliverableRoles { .. }
            | m::ListQuery::ThreadMembers { .. }
            | m::ListQuery::Backlog { .. }
            | m::ListQuery::ReferencesTo { .. }
            | m::ListQuery::ReferencesFrom { .. }
            | m::ListQuery::Links { .. }
            | m::ListQuery::SearchItems { .. } => Some(fleet_contracts::StoredList::BoardItems),
            _ => None,
        },
        m::WorkspaceOperation::Inbox { .. } => Some(fleet_contracts::StoredList::Inbox),
        _ => None,
    };
    let rows =
        if let Some(list) = display {
            let mut skipped = fleet_runtime_ports::SkippedStoredRows::default();
            let mut rows = if matches!(
                &request.operation,
                m::WorkspaceOperation::List {
                    query: m::ListQuery::ThreadMembers { .. },
                    ..
                }
            ) {
                WorkspaceRows::decode_member_list(outcome, &mut skipped)?
            } else {
                WorkspaceRows::decode_display(outcome, &mut skipped)?
            };
            let available = crate::workspace_item_reads::current_items(&rows, &context.actor)
                .into_iter()
                .map(|item| item.item_ref())
                .collect::<std::collections::BTreeSet<_>>();
            rows.listed
                .retain(|listed| available.contains(&listed.item));
            if skipped.count() > 0 {
                runtime.execution.observe(
                    fleet_contracts::CentralObservation::UnreadableStoredRows { list, skipped },
                );
            }
            rows
        } else {
            WorkspaceRows::decode(outcome)?
        };
    if !request.operation.is_write() {
        let admitted = enrich(
            runtime,
            workspace,
            crate::workspace_item_reads::read_answer(&context, &request.operation, &rows)?,
        )
        .await?;
        if matches!(
            admitted.result,
            m::WorkspaceResult::Done(_) | m::WorkspaceResult::NotFound { .. }
        ) {
            runtime.confirm_request_session(confirmation).await?;
        }
        return Ok(admitted);
    }
    drop(admission_turn);
    #[cfg(feature = "test-support")]
    runtime
        .execution
        .pause_points()
        .reached(workspace, fleet_runtime::PausePoint::AfterReads)
        .await;
    let mut resolved = runtime.resolve_command(&request.operation, &actor).await?;
    // A detached creator could reattach while a participant takes over.
    // Keep the standing check and the write in the same organization turn.
    let creator_turn = if let Ok(command) = &mut resolved
        && matches!(
            request.operation,
            m::WorkspaceOperation::ResolveThread { .. }
                | m::WorkspaceOperation::ReopenThread { .. }
                | m::WorkspaceOperation::AddThreadMember { .. }
        )
        && let Some(thread) = rows.threads.first()
        && thread.creator != actor
    {
        let turn = runtime
            .execution
            .take_central_turn()
            .await
            .before_reply(turns);
        command.creator_missing = runtime.thread_creator_missing_held(&thread.creator).await?;
        if command.creator_missing
            && let m::Caller::Person { person_id, .. } = caller.caller()
        {
            command.can_manage_workspace =
                crate::workspace_governance_store::workspace_access::holds_workspace_permission(
                    runtime.execution.statement_host(),
                    caller.organization_id().as_str(),
                    workspace,
                    person_id,
                    m::workspace_membership::WorkspacePermission::ManageWorkspace,
                )
                .await?;
        }
        Some(turn)
    } else {
        None
    };
    let (decision, changes) = match &resolved {
        Ok(command) => {
            match ThreadPostJoin::needed_by(&runtime.execution, &context, command, &rows)? {
                Some(join) => (join.plan(&context, command, &rows), ThreadPostJoin::CHANGES),
                None => (
                    crate::workspace_rule_inputs::run_rule(&context, command, &rows),
                    1,
                ),
            }
        }
        Err(refusal) => (Err(refusal.clone()), 0),
    };
    let (mut batch, answer) = match decision {
        Ok(plan) => {
            // The answer names the last change this batch writes.
            let position = m::ChangePosition::try_from(rows.high_water.get() + changes)
                .map_err(|_| corrupt("position"))?;
            let answer = match plan.answer {
                m::RuleAnswer::Created { item } => m::WorkspaceAnswer::Created { item, position },
                m::RuleAnswer::Updated { item } => m::WorkspaceAnswer::Updated { item, position },
                m::RuleAnswer::Removed { item } => m::WorkspaceAnswer::Removed { item, position },
                m::RuleAnswer::Marked { scope, through } => {
                    m::WorkspaceAnswer::Marked { scope, through }
                }
                m::RuleAnswer::Unchanged => m::WorkspaceAnswer::Unchanged {
                    item: unchanged_item(&request.operation)?,
                },
            };
            (plan.batch, m::WorkspaceResult::Done(answer))
        }
        Err(m::RefusalReason::NotFound { item }) => (
            StatementBatch {
                statements: vec![],
                alarm: AlarmUpdate::Unchanged,
            },
            m::WorkspaceResult::NotFound {
                workspace_id: workspace.clone(),
                item,
            },
        ),
        Err(refusal) => (
            StatementBatch {
                statements: vec![],
                alarm: AlarmUpdate::Unchanged,
            },
            m::WorkspaceResult::Refused(refusal),
        ),
    };
    let mutated = !batch.statements.is_empty();
    let request_id = request
        .request_id
        .as_ref()
        .ok_or_else(|| corrupt("request_id"))?;
    batch.statements.extend(
        fleet_runtime::workspace_request_log::retain_workspace_request(
            request_id,
            &actor,
            &digest,
            &answer,
            &now.to_rfc3339(),
            &cutoff,
        )?,
    );
    {
        // The workspace turn precedes central, matching the drain's lock order.
        // Revocation and the admitted batch cannot pass each other inside this turn.
        let _central = match creator_turn {
            Some(turn) => turn,
            None => runtime
                .execution
                .take_central_turn()
                .await
                .before_reply(turns),
        };
        let confirmation = match runtime.authenticate_request_session(caller).await? {
            Ok(checked) => checked.and_then(|session| session.confirmation),
            Err(reason) => return Ok(reply(m::WorkspaceResult::Refused(reason))),
        };
        if let Err(refusal) = runtime
            .access()
            .admit_workspace(
                runtime,
                caller.caller(),
                caller.connection().attachment_ref(),
                Some(workspace),
            )
            .await?
        {
            return applying_refusal(refusal, |reason| reply(m::WorkspaceResult::Refused(reason)));
        }
        if matches!(
            answer,
            m::WorkspaceResult::Done(
                m::WorkspaceAnswer::Created { .. }
                    | m::WorkspaceAnswer::Updated { .. }
                    | m::WorkspaceAnswer::Removed { .. }
            )
        ) {
            runtime
                .preset_workspace_drain_held(workspace, now, confirmation)
                .await?;
        } else if matches!(answer, m::WorkspaceResult::Done(_)) {
            runtime.confirm_request_session(confirmation).await?;
        }
        let outcome = runtime.execution.batch_workspace(workspace, batch).await;
        if matches!(
            outcome,
            Ok(BatchOutcome::Applied { .. }) | Err(StoreFailure::AnswerLost)
        ) {
            for topic in
                committed_workspace_live_topics(&request.operation, &answer, mutated).topics()
            {
                runtime.live_changes.mark_committed(topic);
            }
        }
        if let Some(result) = store_result(outcome)? {
            return Ok(reply(result));
        }
    }
    #[cfg(feature = "test-support")]
    runtime
        .execution
        .pause_points()
        .reached(workspace, fleet_runtime::PausePoint::AfterStoreApplied)
        .await;
    #[cfg(feature = "test-support")]
    if runtime.execution.take_lost_reply(request_id) {
        return Ok(reply(m::WorkspaceResult::OutcomeUnknown));
    }
    if let Err(error) = runtime.drain_after_request(workspace).await {
        return drain_failure(error);
    }
    enrich(runtime, workspace, answer).await
}
fn drain_failure(error: StoreFailure) -> Result<m::WorkspaceReply, ApplyingRequestFailure> {
    match error {
        StoreFailure::Unavailable | StoreFailure::AnswerLost => {
            Ok(reply(m::WorkspaceResult::OutcomeUnknown))
        }
        error @ (StoreFailure::Corrupt { .. } | StoreFailure::AlarmUnpublishable { .. }) => {
            Err(error.into())
        }
    }
}
async fn enrich<Host: CentralStore, Stores: WorkspaceStores>(
    runtime: &WorkspaceRuntime<Host, Stores>,
    workspace: &m::WorkspaceId,
    result: m::WorkspaceResult,
) -> Result<m::WorkspaceReply, ApplyingRequestFailure> {
    let actors = runtime
        .presented_actor_views(
            Some(workspace),
            fleet_contracts::ActorDisplaySurface::AgentReply,
            crate::workspace_item_reads::actor_ids(&result),
        )
        .await?;
    Ok(m::WorkspaceReply { result, actors })
}

fn committed_workspace_live_topics(
    operation: &m::WorkspaceOperation,
    answer: &m::WorkspaceResult,
    mutated: bool,
) -> central_link_protocol::LiveTopicSet {
    use central_link_protocol::{LiveTopic, LiveTopicSet};
    use m::{WorkspaceAnswer as Answer, WorkspaceOperation as Op, WorkspaceResult as Result};

    let mut topics = LiveTopicSet::default();
    if !mutated
        || !matches!(
            answer,
            Result::Done(Answer::Created { .. } | Answer::Updated { .. } | Answer::Removed { .. })
        )
    {
        return topics;
    }
    match operation {
        Op::CreateThread { addressees, .. } | Op::ThreadPost { addressees, .. } => {
            topics.insert(LiveTopic::Boards);
            if !addressees.is_empty() {
                topics.insert(LiveTopic::Inbox);
            }
        }
        Op::ResolveThread { .. }
        | Op::ReopenThread { .. }
        | Op::JoinThread { .. }
        | Op::AddThreadMember { .. }
        | Op::LeaveThread { .. } => {
            topics.insert(LiveTopic::Boards);
        }
        Op::GrantProjectRole { .. }
        | Op::ReleaseProjectRole { .. }
        | Op::GrantDeliverableRole { .. }
        | Op::ReleaseDeliverableRole { .. } => {
            topics.insert(LiveTopic::Inbox);
        }
        Op::CreateWorkspace { .. }
        | Op::UpdateWorkspace { .. }
        | Op::ArchiveWorkspace
        | Op::CreateArea { .. }
        | Op::ArchiveArea { .. }
        | Op::UpdateArea { .. }
        | Op::CreateProject { .. }
        | Op::UpdateProject { .. }
        | Op::CreateInitiative { .. }
        | Op::UpdateInitiative { .. }
        | Op::SetInitiativeProjects { .. }
        | Op::CreateDeliverable { .. }
        | Op::UpdateDeliverable { .. }
        | Op::SetDeliverableStatus { .. }
        | Op::CreateIssue { .. }
        | Op::UpdateIssue { .. }
        | Op::SetNotifications { .. }
        | Op::AddDependency { .. }
        | Op::RemoveDependency { .. }
        | Op::SetIssueStatus { .. }
        | Op::SetProjectStatus { .. }
        | Op::SetInitiativeStatus { .. }
        | Op::AddBacklogItem { .. }
        | Op::UpdateBacklogItem { .. }
        | Op::RemoveBacklogItem { .. }
        | Op::CloseBacklogItem { .. }
        | Op::AddReference { .. }
        | Op::RemoveReference { .. }
        | Op::AddLink { .. }
        | Op::RemoveLink { .. }
        | Op::WorkLogAdd { .. }
        | Op::ProposeOwnerDecision { .. }
        | Op::Show { .. }
        | Op::List { .. }
        | Op::Inbox { .. }
        | Op::MarkRead { .. } => {}
    }
    topics
}

fn unchanged_item(operation: &m::WorkspaceOperation) -> Result<m::ItemRef, StoreFailure> {
    use m::WorkspaceOperation as Op;
    match operation {
        Op::GrantProjectRole { project_id, .. }
        | Op::ReleaseProjectRole { project_id, .. }
        | Op::SetProjectStatus { project_id, .. } => Ok(m::ItemRef::Project(project_id.clone())),
        Op::UpdateDeliverable { deliverable_id, .. }
        | Op::SetDeliverableStatus { deliverable_id, .. }
        | Op::GrantDeliverableRole { deliverable_id, .. }
        | Op::ReleaseDeliverableRole { deliverable_id, .. } => {
            Ok(m::ItemRef::Deliverable(deliverable_id.clone()))
        }
        Op::SetIssueStatus { issue_id, .. } => Ok(m::ItemRef::Issue(issue_id.clone())),
        Op::SetInitiativeProjects { initiative_id, .. }
        | Op::SetInitiativeStatus { initiative_id, .. } => {
            Ok(m::ItemRef::Initiative(initiative_id.clone()))
        }
        Op::ReopenThread { thread_id }
        | Op::JoinThread { thread_id, .. }
        | Op::SetNotifications { thread_id, .. }
        | Op::AddThreadMember { thread_id, .. } => Ok(m::ItemRef::Thread(thread_id.clone())),
        _ => Err(corrupt("unchanged item")),
    }
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    #[cfg(feature = "test-support")]
    pub async fn request(
        &self,
        caller: &WorkspaceCaller,
        request: m::WorkspaceRequest,
    ) -> Result<m::WorkspaceReply, StoreFailure> {
        // Direct fixture calls consume the answer at this boundary. Production
        // transports carry the token separately through their actual writer.
        let reply = self.request_answer(caller, request).await;
        if let Some(after) = reply.after_reply {
            self.reply_accepted(after).await;
        }
        reply.answer
    }

    pub async fn request_answer(
        &self,
        caller: &WorkspaceCaller,
        request: m::WorkspaceRequest,
    ) -> fleet_engine::Answer<Result<m::WorkspaceReply, StoreFailure>> {
        let result = self.request_with_authority(caller, request).await;
        result.map(|answer| match answer {
            Ok(reply) => Ok(reply),
            Err(ApplyingRequestFailure::Authority(cause)) => {
                Ok(ReplyPayload::workspace_authority_refused(cause))
            }
            Err(ApplyingRequestFailure::Store(error)) => Err(error),
        })
    }

    pub async fn request_with_authority(
        &self,
        caller: &WorkspaceCaller,
        request: m::WorkspaceRequest,
    ) -> fleet_engine::Answer<Result<m::WorkspaceReply, ApplyingRequestFailure>> {
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::BeforeWorkspaceRequestApplying)
            .await;
        // Admission answers for the organization as on main; the due batch that
        // follows checks the stamp once for this event before any unit (P3).
        let turns = fleet_runtime::ReplyTurns::default();
        let result = execute(self, caller, request, &turns).await;
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::AfterWorkspaceExecute)
            .await;
        let after_reply = self
            .prepare_after_reply()
            .await
            .map(|work| work.with_turns(turns));
        let answer = match result {
            Err(ApplyingRequestFailure::Store(
                StoreFailure::Unavailable | StoreFailure::AnswerLost,
            )) => Ok(reply(m::WorkspaceResult::CentralUnavailable)),
            result => result,
        };
        fleet_engine::Answer {
            answer,
            after_reply,
        }
    }
}

#[cfg(test)]
#[path = "workspace_request_gate_test.rs"]
mod tests;
