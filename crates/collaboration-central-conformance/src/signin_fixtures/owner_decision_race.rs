//! Two eligible Persons contend for one fresh proposal on real WebSockets.

use central_link_protocol::SessionRequestProof;
use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use serde_json::json;
use workspace_ids::{ProjectId, SessionRef, WorkspaceId};
use workspace_model::{
    RefusalReason, WorkLogCategory, WorkspaceAnswer, WorkspaceOperation, WorkspaceResult,
    owner_decision::OwnerDecisionDraft,
};

use super::{
    ApprovalLinkFixture, CALL, Person, PersonApprovalRaceFixture, Result, answer, proposal_state,
    safe, text, workspace_call,
};

pub enum OwnerDecisionRaceStep {
    ArmAfterReads,
    UntilHeld,
    UntilBothWaiting,
    Release,
}

pub(super) async fn check_concurrent_owner_decision(
    fixture: &impl PersonApprovalRaceFixture,
    read_workspace: &impl AsyncFn(
        &WorkspaceId,
        Statement,
    ) -> std::result::Result<ReadOutcome, StoreFailure>,
    control_workspace: &impl AsyncFn(&WorkspaceId, OwnerDecisionRaceStep) -> Result<()>,
    session: &(SessionRef, SessionRequestProof),
    workspace: &WorkspaceId,
    project_id: ProjectId,
    [first_person, second_person]: [&Person; 2],
) -> Result<()> {
    let link = fixture.link();
    let target = link.target()?;
    let organization = target.organization_id.as_str();
    let mut machine = link.connect().await?;
    let proposed_body = "A decision with two concurrent approvers";
    let proposed = workspace_call(
        &mut machine,
        0x7e61,
        session,
        workspace,
        WorkspaceOperation::ProposeOwnerDecision {
            draft: OwnerDecisionDraft {
                project_id: project_id.clone(),
                body: proposed_body.to_owned().try_into()?,
                tags: vec![
                    "zeta".to_owned().try_into()?,
                    "alpha".to_owned().try_into()?,
                ],
                supersedes: None,
                deliverable_id: None,
            },
        },
    )
    .await?;
    let WorkspaceResult::Done(WorkspaceAnswer::OwnerDecisionProposed { entry_id }) =
        proposed.result
    else {
        return Err("expected a fresh proposal to race".into());
    };
    let original_proposal = link.read(proposal_state(&entry_id)).await?.rows;
    assert_eq!(original_proposal.len(), 1);
    let persisted_entry = || Statement {
        sql: "SELECT author, body, category, status FROM workspace_work_log_entries WHERE entry_id = ?1",
        args: vec![text(&entry_id)],
    };
    assert!(
        read_workspace(workspace, persisted_entry())
            .await?
            .rows
            .is_empty()
    );

    let mut first = fixture.connect_person(first_person).await?;
    let mut second = fixture.connect_person(second_person).await?;
    let request = json!({"kind":"record","entryId":entry_id});
    let refused_write = WorkspaceOperation::WorkLogAdd {
        project_id,
        body: "A Session cannot supply an owner decision"
            .to_owned()
            .try_into()?,
        tags: vec![],
        category: WorkLogCategory::DecisionOwner,
        supersedes: None,
        deliverable_id: None,
    };
    // The ordinary Workspace write holds the same turn and waits before applying.
    // Its refusal adds no work-log entry. Count both Person waiters before releasing it.
    control_workspace(workspace, OwnerDecisionRaceStep::ArmAfterReads).await?;
    let blocker = workspace_call(&mut machine, 0x7e62, session, workspace, refused_write);
    tokio::pin!(blocker);
    let held = tokio::select! {
        response = &mut blocker => Err(format!("Workspace write completed before holding the turn: {response:?}").into()),
        held = control_workspace(workspace, OwnerDecisionRaceStep::UntilHeld) => held,
    };
    if let Err(error) = held {
        control_workspace(workspace, OwnerDecisionRaceStep::Release).await?;
        return Err(error);
    }

    let first_call = first.call(CALL, organization, &request);
    let second_call = second.call(CALL, organization, &request);
    tokio::pin!(first_call, second_call);
    let contenders_waiting = tokio::select! {
        response = &mut first_call => Err(format!("first Person answered before both waited: {response:?}").into()),
        response = &mut second_call => Err(format!("second Person answered before both waited: {response:?}").into()),
        waiting = control_workspace(workspace, OwnerDecisionRaceStep::UntilBothWaiting) => waiting,
    };
    let released = control_workspace(workspace, OwnerDecisionRaceStep::Release).await;
    contenders_waiting?;
    released?;

    let (first_reply, second_reply, blocker_reply) =
        tokio::try_join!(&mut first_call, &mut second_call, &mut blocker,)?;
    assert_eq!(
        blocker_reply.result,
        WorkspaceResult::Refused(RefusalReason::OwnerDecisionNeedsPerson)
    );
    let first_result = answer(first_reply)?;
    let second_result = answer(second_reply)?;
    let recorded = json!({"kind":"recorded","entryId":entry_id});
    let conflict = json!({"kind":"conflict"});
    let winner = if first_result == recorded && second_result == conflict {
        first_person
    } else if first_result == conflict && second_result == recorded {
        second_person
    } else {
        return Err(format!(
            "expected one recorded decision and one conflict: {first_result}; {second_result}"
        )
        .into());
    };
    let actor = link
        .read(Statement {
            sql: "SELECT actor_id FROM actor_persons WHERE person_id = ?1",
            args: vec![text(&winner.id)],
        })
        .await?
        .rows;
    let [actor_row] = actor.as_slice() else {
        return Err("the winning Person did not resolve to one canonical actor".into());
    };
    let [author] = actor_row.as_slice() else {
        return Err("expected only the winning Person's actor ID".into());
    };
    assert_eq!(
        read_workspace(workspace, persisted_entry()).await?.rows,
        vec![vec![
            author.clone(),
            text(proposed_body),
            text("decisionOwner"),
            text("current")
        ]],
    );
    let persisted_effects = read_workspace(workspace, Statement {
        sql: "SELECT (SELECT count(*) FROM workspace_work_log_tags WHERE entry_id = ?1 AND tag = 'zeta') AS zeta,
                     (SELECT count(*) FROM workspace_work_log_tags WHERE entry_id = ?1 AND tag = 'alpha') AS alpha,
                     (SELECT count(*) FROM workspace_work_log_tags WHERE entry_id = ?1) AS tags,
                     (SELECT count(*) FROM workspace_changes WHERE item_id = ?1 AND item_kind = 'workLogEntry' AND change_kind = 'created') AS changes",
        args: vec![SqlValue::Text(entry_id.to_string())],
    }).await?.rows;
    assert_eq!(
        persisted_effects,
        vec![vec![safe(1)?, safe(1)?, safe(2)?, safe(1)?]]
    );
    let mut retry = fixture.connect_person(winner).await?;
    assert_eq!(
        answer(retry.call(CALL, organization, &request).await?)?,
        recorded
    );
    assert_eq!(
        link.read(proposal_state(&entry_id)).await?.rows,
        original_proposal
    );
    Ok(())
}
