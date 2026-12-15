//! Canonical actor naming and lifetime readback through an enrolled link.
use central_link_protocol::{
    DataFrame, LinkFrame, LinkRequest, ReplyPayload, RequestPayload, SessionRequestProof,
};
use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;
use workspace_ids::{MachineId, SessionRef};
use workspace_model::Caller;

use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::send_frame,
    machine_link_boundary::mail_fixture_correlation,
    session_admission_scenarios::{bind, end, receive_request_answer},
};

pub async fn check_canonical_actor_history(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    machine: MachineId,
    read_central: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
    read_workspace: impl AsyncFn(
        &workspace_ids::WorkspaceId,
        Statement,
    ) -> std::result::Result<ReadOutcome, StoreFailure>,
) -> Result<()> {
    use m::{
        ItemRef, RefusalReason, SessionActorLiveness, WorkspaceOperation as Op, WorkspaceResult,
    };
    use workspace_model as m;
    let lead = bind(socket, organization, &machine, "actor-history-lead").await?;
    let holder = bind(socket, organization, &machine, "actor-history-holder").await?;
    let never_bound = SessionRef {
        machine_id: machine,
        session_id: "actor-history-unbound".parse()?,
    };
    let initial_actors = read_central(actor_ids()).await?.rows;
    let workspace = crate::session_link_scenarios::SESSION_WORKSPACE.parse()?;

    let (ItemRef::Area(area_id), _) = created(
        workspace_call(
            socket,
            0xe801,
            &lead,
            &workspace,
            Op::CreateArea {
                name: "History area".to_owned().try_into()?,
                description: "History".to_owned().try_into()?,
            },
        )
        .await?,
    )?
    else {
        return Err("expected an area".into());
    };
    let (ItemRef::Project(project_id), _) = created(
        workspace_call(
            socket,
            0xe802,
            &lead,
            &workspace,
            Op::CreateProject {
                area_id: area_id.clone(),
                title: "History project".to_owned().try_into()?,
                description: "History".to_owned().try_into()?,
                lead: None,
            },
        )
        .await?,
    )?
    else {
        return Err("expected a project".into());
    };

    let grant = |address| Op::GrantProjectRole {
        project_id: project_id.clone(),
        role: m::ProjectRole::Advisor,
        holder: m::ActorRef::Session(address),
    };
    let unknown = workspace_call(socket, 0xe803, &lead, &workspace, grant(never_bound)).await?;
    assert_eq!(
        unknown.result,
        WorkspaceResult::Refused(RefusalReason::NoSuchSession)
    );
    assert_eq!(read_central(actor_ids()).await?.rows, initial_actors);
    let invented_id: m::ActorIdentityId = "019f0000-0000-7000-8000-00000000e900".parse()?;
    let missing = workspace_call(
        socket,
        0xe80c,
        &lead,
        &workspace,
        Op::GrantProjectRole {
            project_id: project_id.clone(),
            role: m::ProjectRole::Advisor,
            holder: m::ActorRef::Actor(invented_id.clone()),
        },
    )
    .await?;
    assert_eq!(
        missing.result,
        WorkspaceResult::Refused(RefusalReason::UnknownActor {
            actor_identity_id: invented_id
        })
    );
    assert_eq!(read_central(actor_ids()).await?.rows, initial_actors);

    let granted =
        workspace_call(socket, 0xe804, &lead, &workspace, grant(holder.0.clone())).await?;
    assert!(
        matches!(granted.result, WorkspaceResult::Done(m::WorkspaceAnswer::Updated { item: ItemRef::Project(id), .. }) if id == project_id)
    );
    let active = workspace_call(
        socket,
        0xe805,
        &lead,
        &workspace,
        Op::List {
            query: m::ListQuery::ProjectRoles {
                project_id: project_id.clone(),
                include_ended: false,
            },
            cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
            limit: 20_u16.try_into()?,
        },
    )
    .await?;
    let WorkspaceResult::Done(m::WorkspaceAnswer::Page { items, .. }) = &active.result else {
        return Err("expected a page of project roles".into());
    };
    let role = items
        .iter()
        .find_map(|view| match view {
            m::ItemView::ProjectRole(row)
                if row.holder.as_str() == holder.1.central_session_id.as_str() =>
            {
                Some(ItemRef::ProjectRole(row.project_role_id.clone()))
            }
            _ => None,
        })
        .ok_or("the bound holder's role was not listed")?;
    assert!(active.actors.iter().any(|actor| {
        actor.actor_identity_id.as_str() == holder.1.central_session_id.as_str()
            && actor.session_liveness == Some(SessionActorLiveness::Active)
    }));
    let (ItemRef::Thread(thread_id), _) = created(
        workspace_call(
            socket,
            0xe806,
            &holder,
            &workspace,
            Op::CreateThread {
                area_id,
                title: "History thread".to_owned().try_into()?,
                body: "First post".to_owned().try_into()?,
                addressees: vec![],
            },
        )
        .await?,
    )?
    else {
        return Err("expected a thread".into());
    };
    let (post, through) = created(
        workspace_call(
            socket,
            0xe807,
            &holder,
            &workspace,
            Op::ThreadPost {
                thread_id: thread_id.clone(),
                body: "Historical post".to_owned().try_into()?,
                addressees: vec![],
            },
        )
        .await?,
    )?;
    let (entry, _) = created(
        workspace_call(
            socket,
            0xe808,
            &holder,
            &workspace,
            Op::WorkLogAdd {
                project_id,
                body: "Historical entry".to_owned().try_into()?,
                tags: vec![],
                category: m::WorkLogCategory::Log,
                supersedes: None,
                deliverable_id: None,
            },
        )
        .await?,
    )?;
    let mark = workspace_call(
        socket,
        0xe809,
        &holder,
        &workspace,
        Op::MarkRead {
            scope: m::ReadScope::Thread { thread_id },
            through,
        },
    )
    .await?;
    assert!(matches!(
        mark.result,
        WorkspaceResult::Done(m::WorkspaceAnswer::Marked { .. })
    ));
    let marks = || Statement {
        sql: "SELECT actor_identity_id,scope,through_position FROM workspace_read_marks WHERE actor_identity_id=?",
        args: vec![SqlValue::Text(holder.1.central_session_id.to_string())],
    };
    let before = read_workspace(&workspace, marks()).await?.rows;
    assert!(
        !before.is_empty(),
        "the registered holder did not store a read mark"
    );
    end(socket, organization, &holder.1).await?;

    for (key, item) in [(0xe80d, role), (0xe80e, post), (0xe80f, entry)] {
        let reply = workspace_call(
            socket,
            key,
            &lead,
            &workspace,
            Op::Show { item: item.clone() },
        )
        .await?;
        assert!(
            matches!(reply.result, WorkspaceResult::Done(m::WorkspaceAnswer::Item { item: view }) if view.item_ref() == item)
        );
        assert!(reply.actors.iter().any(|actor| {
            actor.actor_identity_id.as_str() == holder.1.central_session_id.as_str()
                && actor.identity
                    == m::Identity::AgentSession {
                        session: holder.0.clone(),
                    }
                && actor.session_liveness == Some(SessionActorLiveness::Ended)
        }));
    }
    assert_eq!(read_workspace(&workspace, marks()).await?.rows, before);
    assert_eq!(read_central(actor_ids()).await?.rows, initial_actors);
    Ok(())
}

fn actor_ids() -> Statement {
    Statement {
        sql: "SELECT actor_id FROM actor_identities ORDER BY actor_id",
        args: vec![],
    }
}

pub(crate) fn created(
    reply: workspace_model::WorkspaceReply,
) -> Result<(workspace_model::ItemRef, workspace_model::ChangePosition)> {
    let workspace_model::WorkspaceResult::Done(workspace_model::WorkspaceAnswer::Created {
        item,
        position,
    }) = reply.result
    else {
        return Err(format!("expected a created workspace item, got {:?}", reply.result).into());
    };
    Ok((item, position))
}

pub(crate) async fn workspace_call(
    socket: &mut WebSocket,
    key: u32,
    session: &(SessionRef, SessionRequestProof),
    workspace: &workspace_ids::WorkspaceId,
    operation: workspace_model::WorkspaceOperation,
) -> Result<workspace_model::WorkspaceReply> {
    let correlation_id = mail_fixture_correlation(key)?;
    let request_id = if operation.is_write() {
        Some(String::from(correlation_id.clone()).parse()?)
    } else {
        None
    };
    let request = LinkRequest::new(
        correlation_id.clone(),
        Caller::Session(session.0.clone()),
        RequestPayload::Workspace(workspace_model::WorkspaceRequest {
            request_id,
            workspace_id: Some(workspace.clone()),
            operation,
        }),
    )?
    .with_session_proof(session.1.clone());
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::Request {
            request: Box::new(request),
        }),
    )
    .await?;
    let DataFrame::Reply {
        correlation_id: returned,
        result,
    } = receive_request_answer(socket).await?
    else {
        return Err("expected the workspace reply".into());
    };
    assert_eq!(returned, correlation_id);
    let ReplyPayload::Workspace(reply) = *result else {
        return Err("expected a workspace result".into());
    };
    Ok(reply)
}
