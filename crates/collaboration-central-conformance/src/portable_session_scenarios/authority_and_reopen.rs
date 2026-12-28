//! Group 1: Owner authorization authority & refusal counterexamples,
//! idempotency & validity bound, enrollment-loss detachment & recovery onto B,
//! single-use consumption, persistent store reopen, same-machine re-enrollment,
//! and lifetime physical-address protection (D111 Option A).
use central_link_protocol::{
    AttachmentGeneration, CentralLinkRpc, LinkCallRefusal, TypedCallResult,
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{
    AuthorizeSessionReattachment, AuthorizeSessionReattachmentRefusal,
    AuthorizeSessionReattachmentReply, EndFleetSessionReply, EndSessionTarget,
    ReattachSessionRefusal, ReattachSessionReply, RegisterFleetSession, RegisterFleetSessionReply,
    RegisterMode, SessionCreator, SessionKind,
};
use workspace_model::{ItemRef, WorkspaceAnswer, WorkspaceResult};

use super::{
    BoundSession, MACHINE_B, MACHINE_NO_ALLOWANCE, PortableSessionFixture, authorize_reattach,
    call_central, call_person_reattach_auth, create_area, create_thread, end_session,
    install_owner_and_member_floors, member_with_fresh_2fa, owner_with_fresh_2fa,
    owner_without_2fa, reattach_and_bind, reattach_raw, reattach_storage_snapshot,
    register_delegate, register_ordinary, text, thread_post, unwrap_auth_reply, uuid_key,
};
use crate::{ConformanceResult as Result, signin_fixtures::OWNER};

async fn full_scenario_snapshot(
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

async fn thread_member_rows(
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

pub async fn run_authority_recovery_and_reopen(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xd101), true)
        .await?;
    let machine_unallowed = fixture
        .enroll_machine(MACHINE_NO_ALLOWANCE, &uuid_key(0xd102), false)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;

    let mut sock_a = fixture.connect_machine(&machine_a.bearer, &[]).await?;
    let mut sock_b = fixture.connect_machine(&machine_b.bearer, &[]).await?;

    // Register S on A, confirm secret via a real workspace mutation (creating an
    // area + thread so board membership/actor/row IDs are persisted), and attach
    // a delegate D under S.
    let session_a =
        register_ordinary(&mut sock_a, &org, &ws, &machine_a, "portable-s1", 0xd110).await?;
    let area_id = create_area(
        &mut sock_a,
        &ws,
        &session_a,
        "Portable Area",
        "Survives move",
        0xd112,
    )
    .await?;
    let thread_id = create_thread(
        &mut sock_a,
        &ws,
        &session_a,
        area_id,
        "Portable Thread",
        "initial post",
        0xd114,
    )
    .await?;
    let delegate_d = register_delegate(
        &mut sock_a,
        &org,
        &ws,
        &machine_a,
        "portable-delegate",
        &session_a,
        0xd116,
    )
    .await?;

    // Also register an ended session and a distinct session on B for refusal tests.
    let ended_session =
        register_ordinary(&mut sock_a, &org, &ws, &machine_a, "ended-s1", 0xd118).await?;
    let end_reply = end_session(
        &mut sock_a,
        &org,
        EndSessionTarget::CentralId {
            session_id: ended_session.central_session_id.clone(),
            attachment_generation: AttachmentGeneration::INITIAL,
        },
        0xd11a,
    )
    .await?;
    assert!(matches!(end_reply, EndFleetSessionReply::Settled { .. }));
    let _b_occupant =
        register_ordinary(&mut sock_b, &org, &ws, &machine_b, "taken-on-b", 0xd11c).await?;

    // Verify S is confirmed before testing authority counterexamples.
    let state_rows = fixture
        .read(Statement {
            sql: "SELECT secret_binding_state, secret_hash, attachment_generation FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![text(session_a.central_session_id.as_str())],
        })
        .await?
        .rows;
    let [s_row] = state_rows.as_slice() else {
        return Err("missing S row before move".into());
    };
    let [binding_state, old_secret_hash, _gen] = s_row.as_slice() else {
        return Err("unexpected S row width before move".into());
    };
    assert_eq!(binding_state, &text("confirmed"));
    let old_secret_hash = old_secret_hash.clone();

    // Capture exact workspace_thread_members row IDs for S's thread BEFORE any move.
    let pre_move_thread_members = thread_member_rows(fixture, &thread_id).await?;
    assert_eq!(
        pre_move_thread_members.len(),
        1,
        "expected exactly 1 thread_member row for S before move, got {pre_move_thread_members:?}"
    );

    // --- Negative authority counterexamples (zero storage mutations!) ---
    let before_negatives = full_scenario_snapshot(fixture, &thread_id).await?;
    let base_auth = |op: u32| -> Result<AuthorizeSessionReattachment> {
        Ok(AuthorizeSessionReattachment {
            operation_id: uuid_key(op).parse()?,
            central_session_id: session_a.central_session_id.clone(),
            target_machine_id: machine_b.machine_id.clone(),
            target_enrollment_id: machine_b.enrollment_id.clone(),
            target_agent_session_id: "portable-on-b".parse()?,
            expected_attachment_generation: AttachmentGeneration::INITIAL,
        })
    };

    // 1. Non-owner (Member) refused.
    let mut member_sock = fixture
        .connect_person(
            &member_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let member_reply =
        call_person_reattach_auth(&mut member_sock, &org, base_auth(0xd120)?, 0xd121).await?;
    assert_eq!(
        unwrap_auth_reply(member_reply, &org)?,
        AuthorizeSessionReattachmentReply::Refused {
            reason: AuthorizeSessionReattachmentRefusal::NotPermitted {},
        }
    );

    // 2. Owner without fresh 2FA refused.
    let mut no_2fa_sock = fixture
        .connect_person(&owner_without_2fa(&org, fixture.now_seconds())?, 300, 600)
        .await?;
    let no_2fa_reply =
        call_person_reattach_auth(&mut no_2fa_sock, &org, base_auth(0xd122)?, 0xd123).await?;
    assert!(matches!(
        unwrap_auth_reply(no_2fa_reply, &org)?,
        AuthorizeSessionReattachmentReply::Refused {
            reason: AuthorizeSessionReattachmentRefusal::SecondFactorRequired { .. },
        }
    ));

    // 3. Wrong organization refused at envelope boundary.
    let mut owner_sock = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            180,
            600,
        )
        .await?;
    let wrong_org: fleet_identity_protocol::OrganizationId = uuid_key(0xd12f).try_into()?;
    let wrong_org_reply =
        call_person_reattach_auth(&mut owner_sock, &wrong_org, base_auth(0xd124)?, 0xd125).await?;
    assert!(matches!(
        wrong_org_reply,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::WrongTarget,
        }
    ));

    // 4. Ended session, stale generation, missing allowance, unknown enrollment, address collision.
    let mut ended_req = base_auth(0xd126)?;
    ended_req.central_session_id = ended_session.central_session_id.clone();
    assert_eq!(
        unwrap_auth_reply(
            call_person_reattach_auth(&mut owner_sock, &org, ended_req, 0xd127).await?,
            &org,
        )?,
        AuthorizeSessionReattachmentReply::Refused {
            reason: AuthorizeSessionReattachmentRefusal::SessionEnded {},
        }
    );

    let mut stale_gen_req = base_auth(0xd128)?;
    stale_gen_req.expected_attachment_generation = AttachmentGeneration::try_from(2_u64)?;
    assert_eq!(
        unwrap_auth_reply(
            call_person_reattach_auth(&mut owner_sock, &org, stale_gen_req, 0xd129).await?,
            &org,
        )?,
        AuthorizeSessionReattachmentReply::Refused {
            reason: AuthorizeSessionReattachmentRefusal::StaleAttachmentGeneration {
                current_generation: AttachmentGeneration::INITIAL,
            },
        }
    );

    let mut no_allow_req = base_auth(0xd12a)?;
    no_allow_req.target_machine_id = machine_unallowed.machine_id.clone();
    no_allow_req.target_enrollment_id = machine_unallowed.enrollment_id.clone();
    assert_eq!(
        unwrap_auth_reply(
            call_person_reattach_auth(&mut owner_sock, &org, no_allow_req, 0xd12b).await?,
            &org,
        )?,
        AuthorizeSessionReattachmentReply::Refused {
            reason: AuthorizeSessionReattachmentRefusal::WorkspaceNotAllowed {},
        }
    );

    let mut bad_enroll_req = base_auth(0xd12c)?;
    bad_enroll_req.target_enrollment_id = uuid_key(0xd1ee).try_into()?;
    assert_eq!(
        unwrap_auth_reply(
            call_person_reattach_auth(&mut owner_sock, &org, bad_enroll_req, 0xd12d).await?,
            &org,
        )?,
        AuthorizeSessionReattachmentReply::Refused {
            reason: AuthorizeSessionReattachmentRefusal::TargetEnrollmentNotActive {},
        }
    );

    let mut collision_req = base_auth(0xd130)?;
    collision_req.target_agent_session_id = "taken-on-b".parse()?;
    assert_eq!(
        unwrap_auth_reply(
            call_person_reattach_auth(&mut owner_sock, &org, collision_req, 0xd131).await?,
            &org,
        )?,
        AuthorizeSessionReattachmentReply::Refused {
            reason: AuthorizeSessionReattachmentRefusal::AddressAlreadyClaimed {},
        }
    );

    // Every refused authorization call wrote ZERO rows across sessions, authorizations, claims, identities, delegates, and board memberships.
    assert_eq!(
        full_scenario_snapshot(fixture, &thread_id).await?,
        before_negatives
    );

    // --- Idempotency, operation conflict, and validity bound ---
    let expected_valid_until_ms = (fixture.now_seconds() + 180) * 1000;
    let idempotent_req = base_auth(0xd132)?;
    let auth_1 = unwrap_auth_reply(
        call_person_reattach_auth(&mut owner_sock, &org, idempotent_req.clone(), 0xd133).await?,
        &org,
    )?;
    let AuthorizeSessionReattachmentReply::Authorized {
        authorization_id: ref auth_id_1,
        valid_until_millis,
        ..
    } = auth_1
    else {
        return Err(format!("expected Authorized, got {auth_1:?}").into());
    };
    let auth_id_1 = auth_id_1.clone();
    assert_eq!(valid_until_millis.0, expected_valid_until_ms);

    let auth_1_replay = unwrap_auth_reply(
        call_person_reattach_auth(&mut owner_sock, &org, idempotent_req, 0xd134).await?,
        &org,
    )?;
    assert_eq!(auth_1_replay, auth_1);

    let mut conflict_req = base_auth(0xd132)?;
    conflict_req.target_agent_session_id = "different-target".parse()?;
    assert_eq!(
        unwrap_auth_reply(
            call_person_reattach_auth(&mut owner_sock, &org, conflict_req, 0xd135).await?,
            &org,
        )?,
        AuthorizeSessionReattachmentReply::Refused {
            reason: AuthorizeSessionReattachmentRefusal::OperationIdReused {},
        }
    );

    // --- Reattach execution counterexamples (zero mutation across complete scenario snapshot!) ---
    let before_mismatch_refusals = full_scenario_snapshot(fixture, &thread_id).await?;
    // Wrong machine A cannot redeem B's authorization.
    assert_eq!(
        reattach_raw(
            &mut sock_a,
            &org,
            auth_id_1.clone(),
            "portable-on-b",
            0xd136
        )
        .await?,
        ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::TargetMismatch {},
        }
    );
    // Wrong agent session id on B refused.
    assert_eq!(
        reattach_raw(
            &mut sock_b,
            &org,
            auth_id_1.clone(),
            "wrong-agent-id",
            0xd137
        )
        .await?,
        ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::TargetMismatch {},
        }
    );
    // Complete snapshot (including authorization consumption state) is byte-for-byte unchanged.
    assert_eq!(
        full_scenario_snapshot(fixture, &thread_id).await?,
        before_mismatch_refusals
    );

    // Advance owner floor revision above snapshot -> OwnerStandingChanged (zero scenario mutations).
    fixture.publish_floors(5, OWNER, 5, "active").await?;
    let before_standing_refusal = full_scenario_snapshot(fixture, &thread_id).await?;
    assert_eq!(
        reattach_raw(
            &mut sock_b,
            &org,
            auth_id_1.clone(),
            "portable-on-b",
            0xd138
        )
        .await?,
        ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::OwnerStandingChanged {},
        }
    );
    assert_eq!(
        full_scenario_snapshot(fixture, &thread_id).await?,
        before_standing_refusal
    );

    // Advance clock past validity bound -> AuthorizationExpired (zero scenario mutations).
    let mut owner_v2 = owner_with_fresh_2fa(&org, fixture.now_seconds())?;
    owner_v2.organization_revision = 5;
    owner_v2.revision = 5;
    let mut owner_sock_v2 = fixture.connect_person(&owner_v2, 60, 600).await?;
    let (expiring_auth, _) = authorize_reattach(
        fixture,
        &mut owner_sock_v2,
        &session_a.central_session_id,
        &machine_b,
        "portable-on-b",
        AttachmentGeneration::INITIAL,
        0xd13a,
    )
    .await?;
    fixture.advance(61).await?;
    let before_expired_refusal = full_scenario_snapshot(fixture, &thread_id).await?;
    assert_eq!(
        reattach_raw(&mut sock_b, &org, expiring_auth, "portable-on-b", 0xd13d).await?,
        ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::AuthorizationExpired {},
        }
    );
    assert_eq!(
        full_scenario_snapshot(fixture, &thread_id).await?,
        before_expired_refusal
    );
    // Confirm S itself has NOT moved or changed hash.
    let s_after_neg = fixture
        .read(Statement {
            sql: "SELECT current_machine_id, attachment_generation, secret_hash FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![text(session_a.central_session_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(
        s_after_neg,
        vec![vec![
            text(machine_a.machine_id.as_str()),
            SqlValue::Integer(1_i64.try_into()?),
            old_secret_hash.clone(),
        ]]
    );

    use central_link_protocol::session_lifecycle_rpc::{CloseSessionRpc, ReopenSessionRpc};
    use fleet_identity_protocol::{
        CloseFleetSession, CloseFleetSessionReply, CloseSessionTarget, ReopenFleetSession,
        ReopenFleetSessionReply, ReopenSessionTarget, SessionCloseCaller,
    };
    let saved = register_ordinary(
        &mut sock_a,
        &org,
        &ws,
        &machine_a,
        "closed-before-move",
        0xde10,
    )
    .await?;
    let reply = call_central::<CloseSessionRpc>(
        &mut sock_a,
        org.clone(),
        CloseFleetSession {
            target: CloseSessionTarget::CentralId {
                session_id: saved.central_session_id.clone(),
                attachment_generation: saved.generation,
            },
            caller: SessionCloseCaller::RouterOperator {},
        },
        0xde11,
    )
    .await?;
    let CloseFleetSessionReply::Closed { closed_at, .. } =
        crate::session_link_scenarios::answer::<CloseSessionRpc>(reply, &org)?
    else {
        return Err("session did not close before enrollment loss".into());
    };

    // --- Enrollment loss on A -> session detaches (not ended!) -> Owner authorizes -> B recovers ---
    let machine_a2 = fixture
        .supersede_machine(machine_a.machine_id.as_str(), &uuid_key(0xd140))
        .await?;
    let detached_rows = fixture
        .read(Statement {
            sql: "SELECT session_state, settled_cause, attachment_generation FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![text(session_a.central_session_id.as_str())],
        })
        .await?
        .rows;
    assert_eq!(
        detached_rows,
        vec![vec![
            text("detached"),
            SqlValue::Null,
            SqlValue::Integer(1_i64.try_into()?),
        ]]
    );

    let mut owner_live = owner_with_fresh_2fa(&org, fixture.now_seconds())?;
    owner_live.organization_revision = 5;
    owner_live.revision = 5;
    let mut owner_sock_live = fixture.connect_person(&owner_live, 300, 600).await?;
    let moved = reattach_and_bind(
        fixture,
        &mut owner_sock_live,
        &mut sock_b,
        &saved,
        &machine_b,
        "closed-after-move",
        0xde12,
    )
    .await?;
    let stored=fixture.read(Statement {
        sql:"SELECT session_state, closed_at FROM actor_machine_sessions WHERE central_session_id=?",
        args:vec![text(saved.central_session_id.as_str())],
    }).await?;
    assert_eq!(
        stored.rows,
        vec![vec![text("closed"), text(closed_at.as_str())]]
    );
    let reply = call_central::<ReopenSessionRpc>(
        &mut sock_b,
        org.clone(),
        ReopenFleetSession {
            target: ReopenSessionTarget::CentralId {
                session_id: moved.central_session_id.clone(),
                attachment_generation: moved.generation,
            },
            caller: SessionCloseCaller::RouterOperator {},
        },
        0xde15,
    )
    .await?;
    assert!(
        matches!(crate::session_link_scenarios::answer::<ReopenSessionRpc>(reply,&org)?,ReopenFleetSessionReply::Reopened{address,..} if address==moved.address)
    );

    let (live_auth_id, _) = authorize_reattach(
        fixture,
        &mut owner_sock_live,
        &session_a.central_session_id,
        &machine_b,
        "portable-on-b",
        AttachmentGeneration::INITIAL,
        0xd142,
    )
    .await?;
    let reattached = reattach_raw(
        &mut sock_b,
        &org,
        live_auth_id.clone(),
        "portable-on-b",
        0xd145,
    )
    .await?;
    let ReattachSessionReply::Reattached {
        central_session_id,
        address,
        enrollment_id,
        attachment_generation,
        secret: new_secret,
    } = reattached
    else {
        return Err(format!("expected Reattached, got {reattached:?}").into());
    };
    assert_eq!(central_session_id, session_a.central_session_id);
    assert_eq!(address.machine_id, machine_b.machine_id);
    assert_eq!(address.session_id.as_str(), "portable-on-b");
    assert_eq!(enrollment_id, machine_b.enrollment_id);
    assert_eq!(
        attachment_generation,
        AttachmentGeneration::try_from(2_u64)?
    );
    assert_ne!(new_secret, session_a.secret);

    // Single-use: second redeem with same authorization_id returns AuthorizationAlreadyUsed.
    assert_eq!(
        reattach_raw(&mut sock_b, &org, live_auth_id, "portable-on-b", 0xd146).await?,
        ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::AuthorizationAlreadyUsed {},
        }
    );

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
    assert_ne!(secret_hash_col, &old_secret_hash);
    let raw_secret_json = serde_json::to_string(&new_secret)?;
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
    // Exact thread_member_id / actor_identity_id / member_role preserved across move to B.
    assert_eq!(
        thread_member_rows(fixture, &thread_id).await?,
        pre_move_thread_members
    );

    // --- Reopen owning store from persistent disk/DO storage ---
    drop(sock_a);
    drop(sock_b);
    drop(member_sock);
    drop(no_2fa_sock);
    drop(owner_sock);
    drop(owner_sock_v2);
    drop(owner_sock_live);
    fixture.reopen_store().await?;
    // Exact thread_member_id / actor_identity_id / member_role preserved after owning-store reopen.
    assert_eq!(
        thread_member_rows(fixture, &thread_id).await?,
        pre_move_thread_members
    );

    let mut sock_a2 = fixture.connect_machine(&machine_a2.bearer, &[]).await?;
    let mut sock_b_reopened = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    let session_b = BoundSession {
        central_session_id: session_a.central_session_id.clone(),
        address,
        enrollment_id,
        generation: attachment_generation,
        secret: new_secret,
    };

    // After reopen: A's old proof fails and A's old-generation End fails before effects.
    let stale_a_write = thread_post(
        &mut sock_a2,
        &ws,
        &session_a,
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
    let mut b_wrong_secret = session_b.clone();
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
        &session_b,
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
        &session_b,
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
