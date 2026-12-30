use super::super::{
    BoundSession, MachineHandle, PortableSessionFixture, call_central, end_session,
    owner_with_fresh_2fa, reattach_and_bind, reattach_storage_snapshot, text, thread_post,
    uuid_key,
};
use crate::ConformanceResult as Result;
use central_link_protocol::{AttachmentGeneration, CentralLinkRpc, TypedCallResult};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{
    EndFleetSessionReply, EndSessionTarget, RegisterFleetSession, RegisterFleetSessionReply,
    RegisterMode, SessionCreator, SessionKind,
};
use workspace_model::{ItemRef, WorkspaceAnswer, WorkspaceResult};

pub(super) async fn full_scenario_snapshot(
    fixture: &impl PortableSessionFixture,
    thread_id: &workspace_ids::ThreadId,
) -> Result<Vec<Vec<SqlValue>>> {
    let mut rows = reattach_storage_snapshot(fixture).await?;
    for sql in [
        "SELECT actor_id, actor_kind FROM actor_identities ORDER BY actor_id",
        "SELECT delegate_session_id, parent_session_id FROM actor_delegates ORDER BY delegate_session_id",
    ] {
        rows.extend(
            fixture
                .read(Statement {
                    sql,
                    args: Vec::new(),
                })
                .await?
                .rows,
        );
    }
    rows.extend(thread_member_rows(fixture, thread_id).await?);
    Ok(rows)
}

pub(super) async fn thread_member_rows(
    fixture: &impl PortableSessionFixture,
    thread_id: &workspace_ids::ThreadId,
) -> Result<Vec<Vec<SqlValue>>> {
    Ok(fixture
        .read_workspace(Statement {
            sql: "SELECT thread_member_id, thread_id, actor_identity_id, member_role, notifications, left_at FROM workspace_thread_members WHERE thread_id=? ORDER BY thread_member_id",
            args: vec![text(thread_id.as_str())],
        })
        .await?
        .rows)
}

pub(super) async fn check_reopened_session(
    fixture: &mut impl PortableSessionFixture,
    machine_a2: &MachineHandle,
    machine_b: &MachineHandle,
    session_a: &BoundSession,
    session_b: &BoundSession,
    thread_id: workspace_ids::ThreadId,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let mut sock_a2 = fixture.connect_machine(&machine_a2.bearer, &[]).await?;
    let mut sock_b_reopened = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    // After reopen: A's old proof fails and A's old-generation End fails before effects.
    let stale_a_write = thread_post(
        &mut sock_a2,
        &ws,
        session_a,
        thread_id.clone(),
        "stale from A",
        0xd150,
    )
    .await?;
    assert!(matches!(stale_a_write.result, WorkspaceResult::Refused(_)));
    assert_eq!(
        end_session(
            &mut sock_a2,
            &org,
            EndSessionTarget::CentralId {
                session_id: session_a.central_session_id.clone(),
                attachment_generation: AttachmentGeneration::INITIAL,
            },
            0xd152,
        )
        .await?,
        EndFleetSessionReply::NoSuchSession {}
    );

    // Lifetime address protection (R4): another distinct identity on A cannot claim `portable-s1`.
    let reclaim_attempt =
        call_central::<central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc>(
            &mut sock_a2,
            org.clone(),
            RegisterFleetSession {
                agent_session_id: "portable-s1".parse()?,
                workspace_id: Some(ws.clone()),
                agent_program: fleet_identity_protocol::HarnessKind::Codex,
                session_kind: SessionKind::Ordinary {},
                creator: SessionCreator::RouterOperator {},
                mode: RegisterMode::Initial {},
                title: None,
                working_folder: None,
                summary: None,
            },
            0xd154,
        )
        .await?;
    let TypedCallResult::Answered { reply } = reclaim_attempt else {
        return Err(format!("expected answered register refusal, got {reclaim_attempt:?}").into());
    };
    let Some(envelope) =
        central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc::take_reply(reply)
    else {
        return Err("unexpected register refusal variant".into());
    };
    assert_eq!(
        envelope.body,
        RegisterFleetSessionReply::AlreadyRegistered {}
    );

    // B's old-secret attempt fails; B's new proof succeeds on the original thread!
    let mut b_wrong_secret = (*session_b).clone();
    b_wrong_secret.secret = session_a.secret.clone();
    let bad_b_write = thread_post(
        &mut sock_b_reopened,
        &ws,
        &b_wrong_secret,
        thread_id.clone(),
        "old secret on B",
        0xd156,
    )
    .await?;
    assert!(matches!(bad_b_write.result, WorkspaceResult::Refused(_)));

    let good_b_write = thread_post(
        &mut sock_b_reopened,
        &ws,
        session_b,
        thread_id.clone(),
        "continued from B",
        0xd158,
    )
    .await?;
    assert!(
        matches!(
            good_b_write.result,
            WorkspaceResult::Done(WorkspaceAnswer::Created {
                item: ItemRef::Post(_),
                ..
            })
        ),
        "expected B to post to original thread, got {good_b_write:?}"
    );

    // --- Same-machine, same-harness re-enrollment recovery ---
    let machine_b2 = fixture
        .supersede_machine(machine_b.machine_id.as_str(), &uuid_key(0xd160))
        .await?;
    let mut sock_b2 = fixture.connect_machine(&machine_b2.bearer, &[]).await?;
    let mut owner_reopened = owner_with_fresh_2fa(&org, fixture.now_seconds())?;
    owner_reopened.organization_revision = 5;
    owner_reopened.revision = 5;
    let mut owner_sock_b2 = fixture.connect_person(&owner_reopened, 300, 600).await?;
    let session_b2 = reattach_and_bind(
        fixture,
        &mut owner_sock_b2,
        &mut sock_b2,
        session_b,
        &machine_b2,
        "portable-on-b",
        0xd162,
    )
    .await?;
    assert_eq!(session_b2.central_session_id, session_a.central_session_id);
    assert_eq!(session_b2.address.machine_id, machine_b.machine_id);
    assert_eq!(session_b2.address.session_id.as_str(), "portable-on-b");
    assert_eq!(session_b2.enrollment_id, machine_b2.enrollment_id);
    assert_eq!(
        session_b2.generation,
        AttachmentGeneration::try_from(3_u64)?
    );

    let after_reenroll = thread_post(
        &mut sock_b2,
        &ws,
        &session_b2,
        thread_id,
        "after same-machine reenroll",
        0xd166,
    )
    .await?;
    assert!(matches!(
        after_reenroll.result,
        WorkspaceResult::Done(WorkspaceAnswer::Created {
            item: ItemRef::Post(_),
            ..
        })
    ));
    Ok(())
}

pub(super) async fn check_moved_identity(
    fixture: &impl PortableSessionFixture,
    machine_a: &MachineHandle,
    machine_b: &MachineHandle,
    session_a: &BoundSession,
    delegate_d: &BoundSession,
    old_secret_hash: &SqlValue,
    new_secret: &fleet_identity_protocol::SessionSecret,
) -> Result<()> {
    // Inspect owning store: immutable launch_* unchanged, current_* moved to B,
    // new secret_hash (raw secret never stored), delegate link & thread membership preserved.
    let moved_rows = fixture
        .read(Statement {
            sql: "SELECT launch_machine_id, launch_enrollment_id, launch_agent_session_id, current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation, secret_hash, session_state FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![text(session_a.central_session_id.as_str())],
        })
        .await?
        .rows;
    let [moved] = moved_rows.as_slice() else {
        return Err("missing moved S row".into());
    };
    let [
        launch_machine,
        launch_enrollment,
        launch_agent,
        current_machine,
        current_enrollment,
        current_agent,
        gen_col,
        secret_hash_col,
        session_state_col,
    ] = moved.as_slice()
    else {
        return Err("unexpected moved S row width".into());
    };
    assert_eq!(launch_machine, &text(machine_a.machine_id.as_str()));
    assert_eq!(launch_enrollment, &text(machine_a.enrollment_id.as_str()));
    assert_eq!(launch_agent, &text("portable-s1"));
    assert_eq!(current_machine, &text(machine_b.machine_id.as_str()));
    assert_eq!(current_enrollment, &text(machine_b.enrollment_id.as_str()));
    assert_eq!(current_agent, &text("portable-on-b"));
    assert_eq!(gen_col, &SqlValue::Integer(2_i64.try_into()?));
    assert_ne!(secret_hash_col, old_secret_hash);
    let raw_secret_json = serde_json::to_string(new_secret)?;
    let raw_secret_text = raw_secret_json.trim_matches('"');
    assert_ne!(secret_hash_col, &text(raw_secret_text));
    assert_eq!(session_state_col, &text("active"));

    let delegate_rows = fixture
        .read(Statement {
            sql: "SELECT parent_session_id FROM actor_delegates WHERE delegate_session_id=?",
            args: vec![text(delegate_d.central_session_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(
        delegate_rows,
        vec![vec![text(session_a.central_session_id.as_str())]]
    );
    Ok(())
}
