//! Keep the workspace fixed while one creator's Central identity becomes contradictory.
use super::{Result, bind, created, workspace_call};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;
use workspace_ids::MachineId;
use workspace_model::{
    self as m, ItemRef, ListQuery, WorkspaceAnswer, WorkspaceOperation as Op, WorkspaceResult,
};

pub async fn check_historical_names(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    machine: MachineId,
    apply: impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
) -> Result<()> {
    let workspace = super::SESSION_WORKSPACE.parse()?;
    let author = bind(socket, organization, &machine, "historical-author").await?;
    let reader = bind(socket, organization, &machine, "historical-reader").await?;
    let id: m::ActorIdentityId = author.1.central_session_id.as_str().parse()?;
    let absent: m::ActorIdentityId = "019f0000-0000-7000-8000-00000000ef00".parse()?;
    let mut key = 0xeb00;
    let mut next_key = || {
        key += 1;
        key
    };
    let (ItemRef::Area(area), _) = created(
        workspace_call(
            socket,
            next_key(),
            &author,
            &workspace,
            Op::CreateArea {
                name: "History".to_owned().try_into()?,
                description: "Historical names".to_owned().try_into()?,
            },
        )
        .await?,
    )?
    else {
        return Err("expected area".into());
    };
    let (ItemRef::Project(project), _) = created(
        workspace_call(
            socket,
            next_key(),
            &author,
            &workspace,
            Op::CreateProject {
                area_id: area.clone(),
                title: "Project".to_owned().try_into()?,
                description: "Historical names".to_owned().try_into()?,
                lead: None,
            },
        )
        .await?,
    )?
    else {
        return Err("expected project".into());
    };
    let (ItemRef::Deliverable(deliverable), _) = created(
        workspace_call(
            socket,
            next_key(),
            &author,
            &workspace,
            Op::CreateDeliverable {
                project_id: project.clone(),
                title: "Deliverable".to_owned().try_into()?,
            },
        )
        .await?,
    )?
    else {
        return Err("expected deliverable".into());
    };
    let (ItemRef::Thread(thread), _) = created(
        workspace_call(
            socket,
            next_key(),
            &author,
            &workspace,
            Op::CreateThread {
                area_id: area.clone(),
                title: "History".to_owned().try_into()?,
                body: "Historical author".to_owned().try_into()?,
                addressees: vec![],
            },
        )
        .await?,
    )?
    else {
        return Err("expected thread".into());
    };
    for operation in [
        Op::GrantDeliverableRole {
            deliverable_id: deliverable.clone(),
            role: m::DeliverableRole::Implementer,
            holder: m::ActorRef::Me,
        },
        Op::WorkLogAdd {
            project_id: project.clone(),
            body: "Historical entry".to_owned().try_into()?,
            tags: vec![],
            category: m::WorkLogCategory::Log,
            supersedes: None,
            deliverable_id: None,
        },
        Op::AddBacklogItem {
            area_id: area.clone(),
            title: "Backlog".to_owned().try_into()?,
            description: "Historical backlog".to_owned().try_into()?,
        },
    ] {
        let reply = workspace_call(socket, next_key(), &author, &workspace, operation).await?;
        assert!(
            matches!(reply.result, WorkspaceResult::Done(_)),
            "{reply:?}"
        );
    }
    for operation in [
        Op::JoinThread {
            thread_id: thread.clone(),
            role: m::MemberRole::Participant,
        },
        Op::ThreadPost {
            thread_id: thread.clone(),
            body: "Historical addressee".to_owned().try_into()?,
            addressees: vec![m::Addressee::Actor {
                actor_identity_id: id.clone(),
            }],
        },
    ] {
        let reply = workspace_call(socket, next_key(), &reader, &workspace, operation).await?;
        assert!(
            matches!(reply.result, WorkspaceResult::Done(_)),
            "{reply:?}"
        );
    }
    for operation in [
        Op::GrantProjectRole {
            project_id: project.clone(),
            role: m::ProjectRole::Advisor,
            holder: m::ActorRef::Actor(absent.clone()),
        },
        Op::AddThreadMember {
            thread_id: thread.clone(),
            actor: absent.clone(),
            role: m::MemberRole::Observer,
        },
        Op::ThreadPost {
            thread_id: thread.clone(),
            body: "Denied".to_owned().try_into()?,
            addressees: vec![m::Addressee::Actor {
                actor_identity_id: absent.clone(),
            }],
        },
    ] {
        let reply = workspace_call(socket, next_key(), &author, &workspace, operation).await?;
        assert_eq!(
            reply.result,
            WorkspaceResult::Refused(m::RefusalReason::UnknownActor {
                actor_identity_id: absent.clone()
            })
        );
    }
    let scope = m::PostScope::Thread {
        thread_id: thread.clone(),
    };
    let mut reads = vec![
        Op::Show {
            item: ItemRef::Project(project.clone()),
        },
        Op::Inbox {
            thread_id: Some(thread.clone()),
            after: None,
            limit: 100.try_into()?,
        },
    ];
    for query in [
        ListQuery::Projects {
            area_id: area.clone(),
        },
        ListQuery::ProjectRoles {
            project_id: project.clone(),
            include_ended: false,
        },
        ListQuery::DeliverableRoles {
            deliverable_id: deliverable,
            include_ended: false,
        },
        ListQuery::ThreadMembers {
            thread_id: thread,
            include_left: false,
        },
        ListQuery::WorkLog {
            project_id: project.clone(),
            tags: vec![],
        },
        ListQuery::Backlog { area_id: area },
        ListQuery::Posts {
            scope: scope.clone(),
        },
        ListQuery::SearchPosts {
            scope,
            text: "Historical".to_owned().try_into()?,
        },
    ] {
        reads.push(Op::List {
            query,
            cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
            limit: 100.try_into()?,
        });
    }
    let mut expectations = Vec::new();
    while let Some(operation) = reads.pop() {
        let mut reply =
            workspace_call(socket, next_key(), &reader, &workspace, operation.clone()).await?;
        assert!(
            matches!(reply.result, WorkspaceResult::Done(_)),
            "{operation:?}: {reply:?}"
        );
        if let WorkspaceResult::Done(WorkspaceAnswer::Page { items, .. }) = &reply.result
            && matches!(
                operation,
                Op::List {
                    query: ListQuery::Posts { .. },
                    ..
                }
            )
        {
            assert_eq!(items.len(), 2);
            for item in items {
                reads.push(Op::Show {
                    item: item.item_ref(),
                });
            }
        }
        if let WorkspaceResult::Done(WorkspaceAnswer::Inbox { entries, .. }) = &reply.result {
            assert!(entries.iter().any(|entry| entry.change.actor == id));
            assert!(
                entries
                    .iter()
                    .any(|entry| matches!(&entry.item, m::ItemView::Post(row) if row.author == id))
            );
        }
        assert!(
            reply.actors.iter().any(|view| view.actor_identity_id == id),
            "{operation:?}: {reply:?}"
        );
        reply.actors.retain(|view| view.actor_identity_id != id);
        expectations.push((operation, reply));
    }
    // The address and title still decode. Only the full standing read sees this fault.
    let change_creator = |from: &str, to: &str| StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: "UPDATE actor_machine_sessions SET creator_kind=? WHERE central_session_id=? AND creator_kind=?",
                args: vec![
                    SqlValue::Text(to.into()),
                    SqlValue::Text(id.to_string()),
                    SqlValue::Text(from.into()),
                ],
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    };
    assert!(matches!(
        apply(change_creator("operator", "invalid")).await?,
        BatchOutcome::Applied { .. }
    ));
    let (members, expected) = expectations
        .iter()
        .find(|(op, _)| {
            matches!(
                op,
                Op::List {
                    query: ListQuery::ThreadMembers { .. },
                    ..
                }
            )
        })
        .ok_or("members")?;
    assert_eq!(expected.actors.len(), 1);
    assert_eq!(
        workspace_call(socket, next_key(), &reader, &workspace, members.clone()).await?,
        *expected
    );
    assert!(matches!(
        apply(change_creator("invalid", "operator")).await?,
        BatchOutcome::Applied { .. }
    ));
    // Leave its session binding in place. A person with a session is contradictory.
    let changed = apply(StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: "UPDATE actor_identities SET actor_kind='person' WHERE actor_id=? AND actor_kind='session'",
                args: vec![SqlValue::Text(id.to_string())],
            }, expect: RowExpectation::Exactly(1),
        }], alarm: AlarmUpdate::Unchanged,
    }).await?;
    assert!(matches!(changed, BatchOutcome::Applied { .. }));
    for (operation, expected) in expectations {
        let observed =
            workspace_call(socket, next_key(), &reader, &workspace, operation.clone()).await?;
        assert_eq!(observed, expected, "{operation:?}");
    }
    let operation = Op::ReleaseProjectRole {
        project_id: project,
        role: m::ProjectRole::Advisor,
    };
    let request = next_key();
    let refused = workspace_call(socket, request, &reader, &workspace, operation.clone()).await?;
    assert!(
        matches!(&refused.result, WorkspaceResult::Refused(m::RefusalReason::NotLead { lead, .. }) if *lead == id)
    );
    assert!(refused.actors.is_empty());
    assert_eq!(
        workspace_call(socket, request, &reader, &workspace, operation).await?,
        refused
    );
    Ok(())
}
