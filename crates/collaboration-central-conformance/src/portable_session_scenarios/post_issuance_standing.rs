//! Dual-host conformance proofs for D111 Option A post-issuance standing changes:
//! 1. Target workspace allowance withdrawn via signed Owner RPC after issuance ->
//!    `WorkspaceNotAllowed`, zero storage mutations, positive control after restoration.
//! 2. Target enrollment revoked via signed Owner RPC & replaced after issuance ->
//!    previous binding closes `Revoked` (reconnect refused), replacement enrollment
//!    refuses `TargetMismatch` with zero mutations (no grant transfer), positive control
//!    with fresh grant for replacement enrollment.
//! 3. Session permanently ended after issuance -> `SessionEnded`, zero storage mutations.
use central_link_protocol::{
    AttachmentGeneration, CentralCall, CentralCallReply, CentralLinkRpc, CorrelationId, DataFrame,
    FrameDirection, LinkFrame, MachineLinkCloseCode, TypedCallResult, decode_text, encode_text,
    person_link_rpc::{
        MachineAllowanceState, RevokeOrganizationMachineEnrollment,
        RevokeOrganizationMachineEnrollmentResult, RevokeOrganizationMachineEnrollmentRpc,
        SetMachineWorkspaceAllowance, SetMachineWorkspaceAllowanceResult,
        SetMachineWorkspaceAllowanceRpc, WorkspaceMembershipReply, WorkspaceMembershipRequest,
        WorkspaceMembershipRpc,
    },
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{
    EndFleetSessionReply, EndSessionTarget, EnrollmentId, OrganizationId, ReattachSessionRefusal,
    ReattachSessionReply,
};
use fleet_rpc::Envelope;
use futures_util::SinkExt;
use reqwest_websocket::{Message, WebSocket};
use workspace_ids::{MachineId, WorkspaceId};
use workspace_model::{ItemRef, WorkspaceAnswer, WorkspaceResult};

use super::{
    BoundSession, MACHINE_B, MACHINE_C, PortableSessionFixture, authorize_reattach, create_area,
    create_thread, end_session, install_owner_and_member_floors, owner_with_fresh_2fa,
    reattach_raw, reattach_storage_snapshot, register_ordinary, text, thread_post, uuid_key,
};
use crate::{
    ConformanceResult as Result, fixture_link_reader::read_fixture_frame, signin_fixtures::Person,
};

fn owner_with_machine_management_2fa(
    organization: &OrganizationId,
    now_seconds: i64,
) -> Result<Person> {
    let mut person = owner_with_fresh_2fa(organization, now_seconds)?;
    person.permissions.extend(
        [
            "workspaceAdmin:allowMachine",
            "workspaceAdmin:withdrawMachine",
            "machine:revoke",
            "workspace:joinAny",
        ]
        .map(str::to_owned),
    );
    Ok(person)
}

/// The Owner adopts a workspace they were never added to (DA-R11): letting a
/// machine in needs that workspace's management (`workspace-collaboration/D8`).
async fn join_as_owner(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    workspace_id: WorkspaceId,
    op_key: u32,
    corr_key: u32,
) -> Result<()> {
    let reply = call_person_rpc(
        socket,
        WorkspaceMembershipRpc::request(Envelope {
            target: organization.clone(),
            body: WorkspaceMembershipRequest::JoinWorkspaceAsOwner {
                operation_id: uuid_key(op_key).parse()?,
                workspace_id,
            },
        }),
        corr_key,
        "person join as owner reply",
    )
    .await?;
    match WorkspaceMembershipRpc::take_reply(reply) {
        Some(envelope) if matches!(*envelope.body, WorkspaceMembershipReply::Member { .. }) => {
            Ok(())
        }
        other => Err(format!("expected the Owner to join, got {other:?}").into()),
    }
}

async fn call_person_rpc(
    socket: &mut WebSocket,
    request: CentralCall,
    corr_key: u32,
    label: &'static str,
) -> Result<CentralCallReply> {
    let correlation: CorrelationId = uuid_key(corr_key).parse()?;
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation.clone(),
        request: Box::new(request),
    });
    socket
        .send(Message::Text(encode_text(
            &frame,
            FrameDirection::ToCentral,
        )?))
        .await?;
    let next = read_fixture_frame(socket, label)
        .await?
        .ok_or_else(|| format!("person socket closed before {label}"))??;
    let Message::Text(wire) = next else {
        return Err(format!("expected text person reply for {label}, got {next:?}").into());
    };
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = decode_text(&wire, FrameDirection::ToRouter)?
    else {
        return Err(format!("unexpected person reply wire for {label}: {wire}").into());
    };
    if correlation_id != correlation {
        return Err(format!("person correlation mismatch for {label}").into());
    }
    let TypedCallResult::Answered { reply } = *result else {
        return Err(format!("expected answered reply for {label}, got {result:?}").into());
    };
    Ok(reply)
}

async fn call_person_set_allowance(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    machine_id: MachineId,
    workspace_id: WorkspaceId,
    state: MachineAllowanceState,
    op_key: u32,
    corr_key: u32,
) -> Result<SetMachineWorkspaceAllowanceResult> {
    let reply = call_person_rpc(
        socket,
        SetMachineWorkspaceAllowanceRpc::request(Envelope {
            target: organization.clone(),
            body: SetMachineWorkspaceAllowance {
                operation_id: uuid_key(op_key).parse()?,
                machine_id,
                workspace_id,
                state,
            },
        }),
        corr_key,
        "person set allowance reply",
    )
    .await?;
    let Some(envelope) = SetMachineWorkspaceAllowanceRpc::take_reply(reply) else {
        return Err("unexpected central call reply variant for set allowance".into());
    };
    if &envelope.target != organization {
        return Err("set allowance reply targeted another organization".into());
    }
    Ok(envelope.body)
}

async fn call_person_revoke_enrollment(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    enrollment_id: EnrollmentId,
    op_key: u32,
    corr_key: u32,
) -> Result<RevokeOrganizationMachineEnrollmentResult> {
    let reply = call_person_rpc(
        socket,
        RevokeOrganizationMachineEnrollmentRpc::request(Envelope {
            target: organization.clone(),
            body: RevokeOrganizationMachineEnrollment {
                operation_id: uuid_key(op_key).parse()?,
                enrollment_id,
            },
        }),
        corr_key,
        "person revoke enrollment reply",
    )
    .await?;
    let Some(envelope) = RevokeOrganizationMachineEnrollmentRpc::take_reply(reply) else {
        return Err("unexpected central call reply variant for revoke enrollment".into());
    };
    if &envelope.target != organization {
        return Err("revoke enrollment reply targeted another organization".into());
    }
    Ok(envelope.body)
}

pub async fn run_post_issuance_standing_changes(
    fixture: &mut impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xd801), true)
        .await?;
    let machine_c1 = fixture
        .enroll_machine(MACHINE_C, &uuid_key(0xd802), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;

    let mut sock_a = fixture.connect_machine(&machine_a.bearer, &[]).await?;
    let mut sock_b = fixture.connect_machine(&machine_b.bearer, &[]).await?;
    let mut sock_c1 = fixture.connect_machine(&machine_c1.bearer, &[]).await?;
    let mut owner_sock = fixture
        .connect_person(
            &owner_with_machine_management_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    join_as_owner(&mut owner_sock, &org, ws.clone(), 0xd8f0, 0xd8f1).await?;

    // --- 2a. Target workspace allowance withdrawn after issuance ---
    let s1 = register_ordinary(&mut sock_a, &org, &ws, &machine_a, "standing-s1", 0xd810).await?;
    let area_id = create_area(
        &mut sock_a,
        &ws,
        &s1,
        "Standing Area",
        "Post-issuance standing checks",
        0xd812,
    )
    .await?;
    let thread_s1 = create_thread(
        &mut sock_a,
        &ws,
        &s1,
        area_id.clone(),
        "Standing S1 Thread",
        "s1 initial post",
        0xd814,
    )
    .await?;

    let (auth_allow, _) = authorize_reattach(
        fixture,
        &mut owner_sock,
        &s1.central_session_id,
        &machine_b,
        "standing-b-1",
        AttachmentGeneration::INITIAL,
        0xd816,
    )
    .await?;

    let withdrawn = call_person_set_allowance(
        &mut owner_sock,
        &org,
        machine_b.machine_id.clone(),
        ws.clone(),
        MachineAllowanceState::Withdrawn,
        0xd818,
        0xd819,
    )
    .await?;
    assert!(
        matches!(
            &withdrawn,
            SetMachineWorkspaceAllowanceResult::Applied { allowance }
                if allowance.state == MachineAllowanceState::Withdrawn
        ),
        "expected Withdrawn allowance receipt, got {withdrawn:?}"
    );
    assert_eq!(
        fixture
            .read(Statement {
                sql: "SELECT state FROM login_machine_allowances WHERE machine_id=? AND workspace_id=?",
                args: vec![text(machine_b.machine_id.as_str()), text(ws.as_str())],
            })
            .await?
            .rows,
        vec![vec![text("withdrawn")]]
    );
    assert_eq!(
        fixture
            .read(Statement {
                sql: "SELECT state, consumed_at FROM actor_session_reattachment_authorizations WHERE authorization_id=?",
                args: vec![text(auth_allow.as_str())],
            })
            .await?
            .rows,
        vec![vec![text("issued"), SqlValue::Null]]
    );

    let before_withdrawn_redeem = reattach_storage_snapshot(fixture).await?;
    let refused_allow = reattach_raw(
        &mut sock_b,
        &org,
        auth_allow.clone(),
        "standing-b-1",
        0xd81a,
    )
    .await?;
    assert_eq!(
        refused_allow,
        ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::WorkspaceNotAllowed {},
        }
    );
    assert_eq!(
        reattach_storage_snapshot(fixture).await?,
        before_withdrawn_redeem
    );

    // Positive control for 2a: restore B's workspace allowance via signed Owner RPC
    // and redeem the still-unconsumed authorization cleanly.
    let restored = call_person_set_allowance(
        &mut owner_sock,
        &org,
        machine_b.machine_id.clone(),
        ws.clone(),
        MachineAllowanceState::Active,
        0xd81c,
        0xd81d,
    )
    .await?;
    assert!(
        matches!(
            &restored,
            SetMachineWorkspaceAllowanceResult::Applied { allowance }
                if allowance.state == MachineAllowanceState::Active
        ),
        "expected Active allowance receipt, got {restored:?}"
    );
    let ReattachSessionReply::Reattached {
        central_session_id: s1_id,
        address: s1_addr,
        enrollment_id: s1_enroll,
        attachment_generation: s1_gen,
        secret: s1_secret,
    } = reattach_raw(&mut sock_b, &org, auth_allow, "standing-b-1", 0xd81e).await?
    else {
        return Err("expected 2a positive control Reattached after allowance restored".into());
    };
    assert_eq!(s1_id, s1.central_session_id);
    assert_eq!(s1_gen, AttachmentGeneration::try_from(2_u64)?);
    let s1_on_b = BoundSession {
        central_session_id: s1_id,
        address: s1_addr,
        enrollment_id: s1_enroll,
        generation: s1_gen,
        secret: s1_secret,
    };
    let s1_post = thread_post(
        &mut sock_b,
        &ws,
        &s1_on_b,
        thread_s1,
        "s1 after allowance restored",
        0xd820,
    )
    .await?;
    assert!(matches!(
        s1_post.result,
        WorkspaceResult::Done(WorkspaceAnswer::Created {
            item: ItemRef::Post(_),
            ..
        })
    ));

    // --- 2b. Target enrollment revoked and replaced after issuance ---
    let s2 = register_ordinary(&mut sock_a, &org, &ws, &machine_a, "standing-s2", 0xd830).await?;
    let thread_s2 = create_thread(
        &mut sock_a,
        &ws,
        &s2,
        area_id.clone(),
        "Standing S2 Thread",
        "s2 initial post",
        0xd832,
    )
    .await?;
    let (auth_c1, _) = authorize_reattach(
        fixture,
        &mut owner_sock,
        &s2.central_session_id,
        &machine_c1,
        "standing-c-1",
        AttachmentGeneration::INITIAL,
        0xd834,
    )
    .await?;

    let revoked = call_person_revoke_enrollment(
        &mut owner_sock,
        &org,
        machine_c1.enrollment_id.clone(),
        0xd836,
        0xd837,
    )
    .await?;
    assert_eq!(
        revoked,
        RevokeOrganizationMachineEnrollmentResult::Revoked {}
    );
    assert_eq!(
        fixture
            .read(Statement {
                sql: "SELECT state, end_reason FROM login_machine_approvals WHERE approval_id=?",
                args: vec![text(machine_c1.enrollment_id.as_str())],
            })
            .await?
            .rows,
        vec![vec![text("ended"), text("owner")]]
    );
    assert_eq!(
        fixture
            .read(Statement {
                sql: "SELECT state, consumed_at FROM actor_session_reattachment_authorizations WHERE authorization_id=?",
                args: vec![text(auth_c1.as_str())],
            })
            .await?
            .rows,
        vec![vec![text("issued"), SqlValue::Null]]
    );

    let before_revoked_c1 = reattach_storage_snapshot(fixture).await?;
    let close_frame = read_fixture_frame(&mut sock_c1, "revoked c1 link close").await?;
    assert!(
        matches!(
            close_frame,
            Some(Ok(Message::Close { code, .. }))
                if MachineLinkCloseCode::from_code(code.into())
                    == Some(MachineLinkCloseCode::Revoked)
        ),
        "expected Revoked close on previous binding sock_c1, got {close_frame:?}"
    );
    drop(sock_c1);
    assert!(
        fixture
            .connect_machine(&machine_c1.bearer, &[])
            .await
            .is_err(),
        "revoked enrollment bearer must not admit a machine link"
    );
    assert_eq!(reattach_storage_snapshot(fixture).await?, before_revoked_c1);

    let machine_c2 = fixture
        .supersede_machine(MACHINE_C, &uuid_key(0xd838))
        .await?;
    assert_ne!(machine_c2.enrollment_id, machine_c1.enrollment_id);
    let c2_allowed = call_person_set_allowance(
        &mut owner_sock,
        &org,
        machine_c2.machine_id.clone(),
        ws.clone(),
        MachineAllowanceState::Active,
        0xd83a,
        0xd83b,
    )
    .await?;
    assert!(matches!(
        c2_allowed,
        SetMachineWorkspaceAllowanceResult::Applied { .. }
    ));
    let mut sock_c2 = fixture.connect_machine(&machine_c2.bearer, &[]).await?;

    // Replacement enrollment MUST NOT inherit the grant issued for enrollment_c1.
    let before_replacement_redeem = reattach_storage_snapshot(fixture).await?;
    let refused_transfer =
        reattach_raw(&mut sock_c2, &org, auth_c1, "standing-c-1", 0xd83c).await?;
    assert_eq!(
        refused_transfer,
        ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::TargetMismatch {},
        }
    );
    assert_eq!(
        reattach_storage_snapshot(fixture).await?,
        before_replacement_redeem
    );

    // Positive control for 2b: fresh Owner grant pinned to enrollment_c2 redeems cleanly.
    let (auth_c2, _) = authorize_reattach(
        fixture,
        &mut owner_sock,
        &s2.central_session_id,
        &machine_c2,
        "standing-c-1",
        AttachmentGeneration::INITIAL,
        0xd83e,
    )
    .await?;
    let ReattachSessionReply::Reattached {
        central_session_id: s2_id,
        address: s2_addr,
        enrollment_id: s2_enroll,
        attachment_generation: s2_gen,
        secret: s2_secret,
    } = reattach_raw(&mut sock_c2, &org, auth_c2, "standing-c-1", 0xd840).await?
    else {
        return Err("expected 2b positive control Reattached on replacement enrollment".into());
    };
    assert_eq!(s2_id, s2.central_session_id);
    assert_eq!(s2_enroll, machine_c2.enrollment_id);
    assert_eq!(s2_gen, AttachmentGeneration::try_from(2_u64)?);
    let s2_on_c2 = BoundSession {
        central_session_id: s2_id,
        address: s2_addr,
        enrollment_id: s2_enroll,
        generation: s2_gen,
        secret: s2_secret,
    };
    let s2_post = thread_post(
        &mut sock_c2,
        &ws,
        &s2_on_c2,
        thread_s2,
        "s2 on replacement enrollment",
        0xd842,
    )
    .await?;
    assert!(matches!(
        s2_post.result,
        WorkspaceResult::Done(WorkspaceAnswer::Created {
            item: ItemRef::Post(_),
            ..
        })
    ));

    // --- 2c. Session permanently ended after issuance ---
    let s3 = register_ordinary(&mut sock_a, &org, &ws, &machine_a, "standing-s3", 0xd850).await?;
    let _thread_s3 = create_thread(
        &mut sock_a,
        &ws,
        &s3,
        area_id,
        "Standing S3 Thread",
        "s3 initial post",
        0xd852,
    )
    .await?;
    let (auth_ended, _) = authorize_reattach(
        fixture,
        &mut owner_sock,
        &s3.central_session_id,
        &machine_b,
        "standing-b-3",
        AttachmentGeneration::INITIAL,
        0xd854,
    )
    .await?;

    let ended = end_session(
        &mut sock_a,
        &org,
        EndSessionTarget::CentralId {
            session_id: s3.central_session_id.clone(),
            attachment_generation: AttachmentGeneration::INITIAL,
        },
        0xd856,
    )
    .await?;
    assert!(matches!(ended, EndFleetSessionReply::Settled { .. }));
    assert_eq!(
        fixture
            .read(Statement {
                sql: "SELECT session_state, settled_cause FROM actor_machine_sessions WHERE central_session_id=?",
                args: vec![text(s3.central_session_id.as_str())],
            })
            .await?
            .rows,
        vec![vec![text("ended"), text("ended_for_good")]]
    );
    assert_eq!(
        fixture
            .read(Statement {
                sql: "SELECT state, consumed_at FROM actor_session_reattachment_authorizations WHERE authorization_id=?",
                args: vec![text(auth_ended.as_str())],
            })
            .await?
            .rows,
        vec![vec![text("issued"), SqlValue::Null]]
    );

    let before_ended_redeem = reattach_storage_snapshot(fixture).await?;
    let refused_ended = reattach_raw(&mut sock_b, &org, auth_ended, "standing-b-3", 0xd858).await?;
    assert_eq!(
        refused_ended,
        ReattachSessionReply::Refused {
            reason: ReattachSessionRefusal::SessionEnded {},
        }
    );
    assert_eq!(
        reattach_storage_snapshot(fixture).await?,
        before_ended_redeem
    );
    Ok(())
}
