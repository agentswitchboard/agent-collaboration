//! Dual-host conformance proof for D111 Option A committed move with a withheld/lost
//! success reply (`beforeSessionReattachReply`): causal non-visibility of the g2 secret,
//! spent-grant replay refusal with zero mutations, signed Owner stale-generation discovery,
//! fresh g2->g3 recovery, exact Board project/deliverable role & thread membership
//! preservation across move and owning-store reopen, and permanent `EndFleetSession`
//! terminal control.
use central_link_protocol::{
    AttachmentGeneration, CentralLinkRpc, CorrelationId, DataFrame, LinkFrame,
    session_lifecycle_rpc::ReattachSessionRpc,
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{
    AuthorizeSessionReattachment, AuthorizeSessionReattachmentRefusal,
    AuthorizeSessionReattachmentReply, EndFleetSessionReply, EndSessionTarget, OrganizationId,
    ReattachSession, ReattachSessionRefusal, ReattachSessionReply, ReattachmentAuthorizationId,
};
use fleet_rpc::Envelope;
use reqwest_websocket::WebSocket;
use workspace_ids::{DeliverableId, ProjectId, ThreadId, WorkspaceId};
use workspace_model::{
    ActorRef, DeliverableRole, ItemRef, ItemView, ListCursor, ListOrder, ListQuery, ProjectRole,
    WorkspaceAnswer, WorkspaceOperation, WorkspaceResult,
};

use super::{
    BoundSession, MACHINE_B, PortableSessionFixture, assert_no_pending_frames, authorize_reattach,
    call_person_reattach_auth, create_area, create_thread, end_session,
    install_owner_and_member_floors, owner_with_fresh_2fa, reattach_raw, reattach_storage_snapshot,
    register_ordinary, send_machine_frame, text, thread_post, unwrap_auth_reply, uuid_key,
    workspace_request,
};
use crate::ConformanceResult as Result;

async fn send_reattach_request(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    authorization_id: ReattachmentAuthorizationId,
    target_agent_session: &str,
    key: u32,
) -> Result<()> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    send_machine_frame(
        socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation,
            request: Box::new(ReattachSessionRpc::request(Envelope {
                target: organization.clone(),
                body: ReattachSession {
                    authorization_id,
                    target_agent_session_id: target_agent_session.parse()?,
                },
            })),
        }),
    )
    .await
}

async fn board_role_storage_snapshot(
    fixture: &impl PortableSessionFixture,
    thread_id: &ThreadId,
    project_id: &ProjectId,
    deliverable_id: &DeliverableId,
) -> Result<Vec<Vec<SqlValue>>> {
    let mut rows = fixture
        .read_workspace(Statement {
            sql: "SELECT thread_member_id, thread_id, actor_identity_id, member_role, notifications, left_at FROM workspace_thread_members WHERE thread_id=? ORDER BY thread_member_id",
            args: vec![text(thread_id.as_str())],
        })
        .await?
        .rows;
    rows.extend(
        fixture
            .read_workspace(Statement {
                sql: "SELECT project_role_id, project_id, role, holder, ended_at FROM workspace_project_roles WHERE project_id=? ORDER BY project_role_id",
                args: vec![text(project_id.as_str())],
            })
            .await?
            .rows,
    );
    rows.extend(
        fixture
            .read_workspace(Statement {
                sql: "SELECT deliverable_role_id, deliverable_id, role, holder, ended_at FROM workspace_deliverable_roles WHERE deliverable_id=? ORDER BY deliverable_role_id",
                args: vec![text(deliverable_id.as_str())],
            })
            .await?
            .rows,
    );
    Ok(rows)
}

async fn list_project_role_rows(
    socket: &mut WebSocket,
    workspace: &WorkspaceId,
    session: &BoundSession,
    project_id: &ProjectId,
    key: u32,
) -> Result<Vec<(String, ProjectRole, String)>> {
    let reply = workspace_request(
        socket,
        workspace,
        session,
        WorkspaceOperation::List {
            query: ListQuery::ProjectRoles {
                project_id: project_id.clone(),
                include_ended: false,
            },
            cursor: ListCursor::start(ListOrder::OldestFirst),
            limit: 20_u16.try_into()?,
        },
        key,
    )
    .await?;
    let WorkspaceResult::Done(WorkspaceAnswer::Page { items, .. }) = reply.result else {
        return Err(format!("expected ProjectRoles page, got {reply:?}").into());
    };
    Ok(items
        .into_iter()
        .filter_map(|item| match item {
            ItemView::ProjectRole(row) => Some((
                row.project_role_id.as_str().to_owned(),
                row.role,
                row.holder.as_str().to_owned(),
            )),
            _ => None,
        })
        .collect())
}

async fn list_deliverable_role_rows(
    socket: &mut WebSocket,
    workspace: &WorkspaceId,
    session: &BoundSession,
    deliverable_id: &DeliverableId,
    key: u32,
) -> Result<Vec<(String, DeliverableRole, String)>> {
    let reply = workspace_request(
        socket,
        workspace,
        session,
        WorkspaceOperation::List {
            query: ListQuery::DeliverableRoles {
                deliverable_id: deliverable_id.clone(),
                include_ended: false,
            },
            cursor: ListCursor::start(ListOrder::OldestFirst),
            limit: 20_u16.try_into()?,
        },
        key,
    )
    .await?;
    let WorkspaceResult::Done(WorkspaceAnswer::Page { items, .. }) = reply.result else {
        return Err(format!("expected DeliverableRoles page, got {reply:?}").into());
    };
    Ok(items
        .into_iter()
        .filter_map(|item| match item {
            ItemView::DeliverableRole(row) => Some((
                row.deliverable_role_id.as_str().to_owned(),
                row.role,
                row.holder.as_str().to_owned(),
            )),
            _ => None,
        })
        .collect())
}

pub async fn run_committed_move_lost_reply_recovery(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xd701), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;

    let mut sock_a = fixture.connect_machine(&machine_a.bearer, &[]).await?;
    let mut sock_b = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    let mut owner_sock = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;

    // 1. Register and confirm a real g1 session on A with persisted Board thread,
    //    project roles (Lead + Advisor), and deliverable role (Implementer).
    let session_a =
        register_ordinary(&mut sock_a, &org, &ws, &machine_a, "lost-reply-a", 0xd710).await?;
    let area_id = create_area(
        &mut sock_a,
        &ws,
        &session_a,
        "Lost Reply Area",
        "Survives withheld reply",
        0xd712,
    )
    .await?;
    let thread_id = create_thread(
        &mut sock_a,
        &ws,
        &session_a,
        area_id.clone(),
        "Lost Reply Thread",
        "initial post on A",
        0xd714,
    )
    .await?;
    let project_reply = workspace_request(
        &mut sock_a,
        &ws,
        &session_a,
        WorkspaceOperation::CreateProject {
            area_id,
            title: "Lost Reply Project".to_owned().try_into()?,
            description: "Role stability across move and reopen"
                .to_owned()
                .try_into()?,
            lead: None,
        },
        0xd716,
    )
    .await?;
    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Project(project_id),
        ..
    }) = project_reply.result
    else {
        return Err(format!("expected Created Project, got {project_reply:?}").into());
    };
    let grant_proj = workspace_request(
        &mut sock_a,
        &ws,
        &session_a,
        WorkspaceOperation::GrantProjectRole {
            project_id: project_id.clone(),
            role: ProjectRole::Advisor,
            holder: ActorRef::Session(session_a.address.clone()),
        },
        0xd718,
    )
    .await?;
    assert!(matches!(
        grant_proj.result,
        WorkspaceResult::Done(WorkspaceAnswer::Updated { .. })
    ));
    let deliv_reply = workspace_request(
        &mut sock_a,
        &ws,
        &session_a,
        WorkspaceOperation::CreateDeliverable {
            project_id: project_id.clone(),
            title: "Lost Reply Deliverable".to_owned().try_into()?,
        },
        0xd71a,
    )
    .await?;
    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Deliverable(deliverable_id),
        ..
    }) = deliv_reply.result
    else {
        return Err(format!("expected Created Deliverable, got {deliv_reply:?}").into());
    };
    let grant_deliv = workspace_request(
        &mut sock_a,
        &ws,
        &session_a,
        WorkspaceOperation::GrantDeliverableRole {
            deliverable_id: deliverable_id.clone(),
            role: DeliverableRole::Implementer,
            holder: ActorRef::Session(session_a.address.clone()),
        },
        0xd71c,
    )
    .await?;
    assert!(matches!(
        grant_deliv.result,
        WorkspaceResult::Done(WorkspaceAnswer::Updated { .. })
    ));

    let pre_project_roles =
        list_project_role_rows(&mut sock_a, &ws, &session_a, &project_id, 0xd71e).await?;
    assert_eq!(pre_project_roles.len(), 2, "{pre_project_roles:?}");
    assert!(pre_project_roles.iter().any(|(_, role, holder)| {
        *role == ProjectRole::Lead && holder == session_a.central_session_id.as_str()
    }));
    assert!(pre_project_roles.iter().any(|(_, role, holder)| {
        *role == ProjectRole::Advisor && holder == session_a.central_session_id.as_str()
    }));
    let pre_deliverable_roles =
        list_deliverable_role_rows(&mut sock_a, &ws, &session_a, &deliverable_id, 0xd720).await?;
    let [(_, deliv_role, deliv_holder)] = pre_deliverable_roles.as_slice() else {
        return Err(format!("expected 1 deliverable role, got {pre_deliverable_roles:?}").into());
    };
    assert_eq!(*deliv_role, DeliverableRole::Implementer);
    assert_eq!(deliv_holder, session_a.central_session_id.as_str());
    let pre_board_storage =
        board_role_storage_snapshot(fixture, &thread_id, &project_id, &deliverable_id).await?;

    let g1_rows = fixture
        .read(Statement {
            sql: "SELECT secret_binding_state, secret_hash, attachment_generation FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![text(session_a.central_session_id.as_str())],
        })
        .await?
        .rows;
    let [g1_row] = g1_rows.as_slice() else {
        return Err("missing g1 session row".into());
    };
    let [g1_binding_state, g1_secret_hash, g1_generation] = g1_row.as_slice() else {
        return Err(format!("unexpected g1 row width: {g1_row:?}").into());
    };
    assert_eq!(g1_binding_state, &text("confirmed"));
    assert_eq!(g1_generation, &SqlValue::Integer(1.try_into()?));
    let g1_secret_hash = g1_secret_hash.clone();

    // 2. Authorize A(g1) -> B(g2), hold AFTER commit and BEFORE reply delivery,
    //    inspect committed g2 state, and close sock_b BEFORE releasing the hold
    //    so the caller is causally guaranteed never to receive the g2 secret.
    let (auth_g1, _) = authorize_reattach(
        fixture,
        &mut owner_sock,
        &session_a.central_session_id,
        &machine_b,
        "lost-reply-b",
        AttachmentGeneration::INITIAL,
        0xd722,
    )
    .await?;

    fixture.hold_central("beforeSessionReattachReply").await?;
    send_reattach_request(&mut sock_b, &org, auth_g1.clone(), "lost-reply-b", 0xd724).await?;
    fixture
        .until_held_central("beforeSessionReattachReply")
        .await?;

    let g2_rows = fixture
        .read(Statement {
            sql: "SELECT launch_machine_id, launch_enrollment_id, launch_agent_session_id, current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation, secret_hash, secret_binding_state, session_state FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![text(session_a.central_session_id.as_str())],
        })
        .await?
        .rows;
    let [g2_row] = g2_rows.as_slice() else {
        return Err("missing g2 session row while held".into());
    };
    let [
        g2_launch_machine,
        g2_launch_enrollment,
        g2_launch_agent_session,
        g2_current_machine,
        g2_current_enrollment,
        g2_current_agent_session,
        g2_generation,
        g2_secret_hash,
        g2_binding_state,
        g2_session_state,
    ] = g2_row.as_slice()
    else {
        return Err(format!("unexpected g2 row width: {g2_row:?}").into());
    };
    assert_eq!(g2_launch_machine, &text(machine_a.machine_id.as_str()));
    assert_eq!(
        g2_launch_enrollment,
        &text(machine_a.enrollment_id.as_str())
    );
    assert_eq!(g2_launch_agent_session, &text("lost-reply-a"));
    assert_eq!(g2_current_machine, &text(machine_b.machine_id.as_str()));
    assert_eq!(
        g2_current_enrollment,
        &text(machine_b.enrollment_id.as_str())
    );
    assert_eq!(g2_current_agent_session, &text("lost-reply-b"));
    assert_eq!(g2_generation, &SqlValue::Integer(2.try_into()?));
    assert_ne!(g2_secret_hash, &g1_secret_hash);
    assert_eq!(g2_binding_state, &text("unconfirmed"));
    assert_eq!(g2_session_state, &text("active"));
    let g2_secret_hash = g2_secret_hash.clone();

    let auth1_rows = fixture
        .read(Statement {
            sql: "SELECT state, consumed_at FROM actor_session_reattachment_authorizations WHERE authorization_id=?",
            args: vec![text(auth_g1.as_str())],
        })
        .await?
        .rows;
    assert!(
        matches!(
            auth1_rows.as_slice(),
            [row] if matches!(row.as_slice(), [state, SqlValue::Text(_)] if state == &text("consumed"))
        ),
        "expected consumed auth_g1 while held, got {auth1_rows:?}"
    );

    // Replace and drop sock_b BEFORE releasing the hold: caller never observes g2 secret.
    let mut sock_b2 = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    drop(sock_b);
    fixture
        .release_central("beforeSessionReattachReply")
        .await?;
    assert_no_pending_frames(&mut sock_b2).await?;

    // 3. Replaying the spent authorization on sock_b2 refuses with zero mutations.
    let before_replay_1 = reattach_storage_snapshot(fixture).await?;
    let replay_1 = reattach_raw(&mut sock_b2, &org, auth_g1, "lost-reply-b", 0xd726).await?;
    assert_eq!(
        replay_1,
        ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::AuthorizationAlreadyUsed {},
        }
    );
    assert_eq!(reattach_storage_snapshot(fixture).await?, before_replay_1);

    // 4. Signed Owner discovers committed generation=2 via stale expected_attachment_generation=1,
    //    then issues a fresh grant pinned to generation=2 and redeems on B for g3.
    let stale_owner_reply = unwrap_auth_reply(
        call_person_reattach_auth(
            &mut owner_sock,
            &org,
            AuthorizeSessionReattachment {
                operation_id: uuid_key(0xd728).parse()?,
                central_session_id: session_a.central_session_id.clone(),
                target_machine_id: machine_b.machine_id.clone(),
                target_enrollment_id: machine_b.enrollment_id.clone(),
                target_agent_session_id: "lost-reply-b".parse()?,
                expected_attachment_generation: AttachmentGeneration::INITIAL,
            },
            0xd729,
        )
        .await?,
        &org,
    )?;
    let AuthorizeSessionReattachmentReply::Refused {
        reason:
            AuthorizeSessionReattachmentRefusal::StaleAttachmentGeneration { current_generation },
    } = stale_owner_reply
    else {
        return Err(
            format!("expected StaleAttachmentGeneration, got {stale_owner_reply:?}").into(),
        );
    };
    assert_eq!(current_generation, AttachmentGeneration::try_from(2_u64)?);

    let (auth_g2, _) = authorize_reattach(
        fixture,
        &mut owner_sock,
        &session_a.central_session_id,
        &machine_b,
        "lost-reply-b",
        current_generation,
        0xd72a,
    )
    .await?;
    let g3_reply =
        reattach_raw(&mut sock_b2, &org, auth_g2.clone(), "lost-reply-b", 0xd72c).await?;
    let ReattachSessionReply::Reattached {
        central_session_id,
        address,
        enrollment_id,
        attachment_generation,
        secret: g3_secret,
    } = g3_reply
    else {
        return Err(format!("expected g3 Reattached reply, got {g3_reply:?}").into());
    };
    assert_eq!(central_session_id, session_a.central_session_id);
    assert_eq!(address.machine_id, machine_b.machine_id);
    assert_eq!(address.session_id.as_str(), "lost-reply-b");
    assert_eq!(enrollment_id, machine_b.enrollment_id);
    assert_eq!(
        attachment_generation,
        AttachmentGeneration::try_from(3_u64)?
    );
    assert_ne!(g3_secret, session_a.secret);
    let session_b_g3 = BoundSession {
        central_session_id,
        address,
        enrollment_id,
        generation: attachment_generation,
        secret: g3_secret,
    };

    // 5. Prove original central_session_id authenticates at g3, posts to its original
    //    thread, refuses A's stale g1 secret, holds a third distinct secret_hash, and
    //    keeps exact project/deliverable roles & thread membership intact.
    let stale_a_post = thread_post(
        &mut sock_a,
        &ws,
        &session_a,
        thread_id.clone(),
        "stale g1 on A",
        0xd72e,
    )
    .await?;
    assert!(matches!(stale_a_post.result, WorkspaceResult::Refused(_)));

    let recovered_post = thread_post(
        &mut sock_b2,
        &ws,
        &session_b_g3,
        thread_id.clone(),
        "recovered post at g3",
        0xd730,
    )
    .await?;
    assert!(matches!(
        recovered_post.result,
        WorkspaceResult::Done(WorkspaceAnswer::Created {
            item: ItemRef::Post(_),
            ..
        })
    ));

    let g3_rows = fixture
        .read(Statement {
            sql: "SELECT secret_binding_state, secret_hash, attachment_generation FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![text(session_a.central_session_id.as_str())],
        })
        .await?
        .rows;
    let [g3_row] = g3_rows.as_slice() else {
        return Err("missing g3 session row".into());
    };
    let [g3_binding_state, g3_secret_hash, g3_generation] = g3_row.as_slice() else {
        return Err(format!("unexpected g3 row width: {g3_row:?}").into());
    };
    assert_eq!(g3_binding_state, &text("confirmed"));
    assert_ne!(g3_secret_hash, &g1_secret_hash);
    assert_ne!(g3_secret_hash, &g2_secret_hash);
    assert_eq!(g3_generation, &SqlValue::Integer(3.try_into()?));

    assert_eq!(
        list_project_role_rows(&mut sock_b2, &ws, &session_b_g3, &project_id, 0xd732).await?,
        pre_project_roles
    );
    assert_eq!(
        list_deliverable_role_rows(&mut sock_b2, &ws, &session_b_g3, &deliverable_id, 0xd734)
            .await?,
        pre_deliverable_roles
    );
    assert_eq!(
        board_role_storage_snapshot(fixture, &thread_id, &project_id, &deliverable_id).await?,
        pre_board_storage
    );

    // 6. Reopen persistent owning store and verify exact persisted state, auth/post,
    //    exact Board project/deliverable roles, replay refusal, and permanent End control.
    let before_reopen = reattach_storage_snapshot(fixture).await?;
    drop(sock_a);
    drop(sock_b2);
    drop(owner_sock);
    fixture.reopen_store().await?;
    assert_eq!(reattach_storage_snapshot(fixture).await?, before_reopen);
    assert_eq!(
        board_role_storage_snapshot(fixture, &thread_id, &project_id, &deliverable_id).await?,
        pre_board_storage
    );

    let mut sock_b3 = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    let reopened_post = thread_post(
        &mut sock_b3,
        &ws,
        &session_b_g3,
        thread_id.clone(),
        "post after reopen at g3",
        0xd736,
    )
    .await?;
    assert!(matches!(
        reopened_post.result,
        WorkspaceResult::Done(WorkspaceAnswer::Created {
            item: ItemRef::Post(_),
            ..
        })
    ));
    assert_eq!(
        list_project_role_rows(&mut sock_b3, &ws, &session_b_g3, &project_id, 0xd738).await?,
        pre_project_roles
    );
    assert_eq!(
        list_deliverable_role_rows(&mut sock_b3, &ws, &session_b_g3, &deliverable_id, 0xd73a)
            .await?,
        pre_deliverable_roles
    );

    let before_replay_2 = reattach_storage_snapshot(fixture).await?;
    let replay_2 = reattach_raw(&mut sock_b3, &org, auth_g2, "lost-reply-b", 0xd73c).await?;
    assert_eq!(
        replay_2,
        ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::AuthorizationAlreadyUsed {},
        }
    );
    assert_eq!(reattach_storage_snapshot(fixture).await?, before_replay_2);

    let ended = end_session(
        &mut sock_b3,
        &org,
        EndSessionTarget::CentralId {
            session_id: session_b_g3.central_session_id.clone(),
            attachment_generation: AttachmentGeneration::try_from(3_u64)?,
        },
        0xd73e,
    )
    .await?;
    assert!(matches!(ended, EndFleetSessionReply::Settled { .. }));
    assert_eq!(
        fixture
            .read(Statement {
                sql: "SELECT session_state, settled_cause FROM actor_machine_sessions WHERE central_session_id=?",
                args: vec![text(session_b_g3.central_session_id.as_str())],
            })
            .await?
            .rows,
        vec![vec![text("ended"), text("ended_for_good")]]
    );
    let post_after_end = thread_post(
        &mut sock_b3,
        &ws,
        &session_b_g3,
        thread_id,
        "after permanent end",
        0xd740,
    )
    .await?;
    assert!(matches!(post_after_end.result, WorkspaceResult::Refused(_)));

    let mut owner_after_reopen = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let ended_auth_reply = unwrap_auth_reply(
        call_person_reattach_auth(
            &mut owner_after_reopen,
            &org,
            AuthorizeSessionReattachment {
                operation_id: uuid_key(0xd742).parse()?,
                central_session_id: session_b_g3.central_session_id.clone(),
                target_machine_id: machine_b.machine_id.clone(),
                target_enrollment_id: machine_b.enrollment_id.clone(),
                target_agent_session_id: "lost-reply-b-after-end".parse()?,
                expected_attachment_generation: AttachmentGeneration::try_from(3_u64)?,
            },
            0xd743,
        )
        .await?,
        &org,
    )?;
    assert_eq!(
        ended_auth_reply,
        AuthorizeSessionReattachmentReply::Refused {
            reason: AuthorizeSessionReattachmentRefusal::SessionEnded {},
        }
    );
    Ok(())
}
