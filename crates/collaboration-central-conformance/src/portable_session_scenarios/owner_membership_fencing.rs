//! The Owner's reattachment authorization is witnessed by the Owner-only
//! `workspace:joinAny` (never `approval:decide`) and pinned to the membership
//! it was issued under (`workspace-collaboration/DEL-04`):
//! 1. After the Owner leaves the session's workspace, its sessions are hidden:
//!    the issuing operation's replay and a fresh authorization of an active,
//!    an ended or a missing session all answer `SessionNotFound`, and the
//!    claim is refused `OwnerStandingChanged`.
//! 2. After the Owner rejoins at a new incarnation, the same replay and claim
//!    are still refused: removal retired the authorization for good.
//! 3. An authorization with no recorded incarnation (a row from before
//!    migration 0028) never authorizes: its issuing operation's replay is
//!    refused `NotPermitted` and its claim `OwnerStandingChanged`.
//!
//! Every refusal leaves the session, authorization and claim tables untouched;
//! a fresh authorization under the new incarnation is the positive control.
use central_link_protocol::{
    AttachmentGeneration,
    person_link_rpc::{WorkspaceMembershipReply, WorkspaceMembershipRequest},
};
use central_storage::{AlarmUpdate, GuardedStatement, RowExpectation, Statement, StatementBatch};
use fleet_identity_protocol::{
    AuthorizeSessionReattachment, AuthorizeSessionReattachmentRefusal,
    AuthorizeSessionReattachmentReply, EndFleetSessionReply, EndSessionTarget,
    ReattachSessionRefusal, ReattachSessionReply,
};
use workspace_model::workspace_membership::WorkspaceRole;

use super::{
    MACHINE_B, PortableSessionFixture, authorize_reattach, call_person_reattach_auth, end_session,
    install_owner_and_member_floors, owner_with_fresh_2fa,
    owner_witness::{join_as_owner, leave_workspace, membership_call},
    reattach_raw, reattach_storage_snapshot, register_ordinary, text, unwrap_auth_reply, uuid_key,
};
use crate::{ConformanceResult as Result, signin_fixtures::Person};

pub async fn run_owner_membership_fencing(fixture: &mut impl PortableSessionFixture) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let machine_a = fixture.machine_a()?;
    let machine_b = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xe701), true)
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
    add_second_manager(fixture, &mut owner_sock, 0xe702, 0xe703).await?;

    let session = register_ordinary(&mut sock_a, &org, &ws, &machine_a, "fenced-s", 0xe710).await?;
    let ended = register_ordinary(&mut sock_a, &org, &ws, &machine_a, "fenced-end", 0xe714).await?;
    let ending = end_session(
        &mut sock_a,
        &org,
        EndSessionTarget::CentralId {
            session_id: ended.central_session_id.clone(),
            attachment_generation: AttachmentGeneration::INITIAL,
        },
        0xe716,
    )
    .await?;
    if !matches!(ending, EndFleetSessionReply::Settled { .. }) {
        return Err(format!("expected the second session to end, got {ending:?}").into());
    }
    let issue = AuthorizeSessionReattachment {
        operation_id: uuid_key(0xe712).parse()?,
        central_session_id: session.central_session_id.clone(),
        target_machine_id: machine_b.machine_id.clone(),
        target_enrollment_id: machine_b.enrollment_id.clone(),
        target_agent_session_id: "fenced-on-b".parse()?,
        expected_attachment_generation: AttachmentGeneration::INITIAL,
    };
    // `approval:decide` with a fresh factor is no longer the witness: only the
    // Owner-only `workspace:joinAny` is.
    let mut decider = Person::owner(org.as_str(), fixture.now_seconds())?;
    decider.second_factor_at = Some(fixture.now_seconds() - 5);
    let mut decider_sock = fixture.connect_person(&decider, 300, 600).await?;
    let decider_reply =
        call_person_reattach_auth(&mut decider_sock, &org, issue.clone(), 0xe711).await?;
    assert_eq!(
        unwrap_auth_reply(decider_reply, &org)?,
        AuthorizeSessionReattachmentReply::Refused {
            reason: AuthorizeSessionReattachmentRefusal::NotPermitted {},
        }
    );
    let issued = unwrap_auth_reply(
        call_person_reattach_auth(&mut owner_sock, &org, issue.clone(), 0xe713).await?,
        &org,
    )?;
    let AuthorizeSessionReattachmentReply::Authorized {
        authorization_id: first_authorization,
        ..
    } = issued.clone()
    else {
        return Err(format!("expected the member Owner to authorize, got {issued:?}").into());
    };
    let not_permitted = AuthorizeSessionReattachmentReply::Refused {
        reason: AuthorizeSessionReattachmentRefusal::NotPermitted {},
    };
    let standing_changed = ReattachSessionReply::Refused {
        reason: ReattachSessionRefusal::OwnerStandingChanged {},
    };

    // 1. The Owner leaves: no replay, no claim. Outside the workspace the
    //    session is hidden, so the replay answers like a missing session.
    leave_workspace(&mut owner_sock, &org, ws.clone(), 0xe720, 0xe721).await?;
    let before_left = reattach_storage_snapshot(fixture).await?;
    let hidden = AuthorizeSessionReattachmentReply::Refused {
        reason: AuthorizeSessionReattachmentRefusal::SessionNotFound {},
    };
    let replay = call_person_reattach_auth(&mut owner_sock, &org, issue.clone(), 0xe722).await?;
    assert_eq!(unwrap_auth_reply(replay, &org)?, hidden);
    // A fresh authorization learns nothing either (DA-R2, R5): an active and
    // an ended session in the unjoined workspace answer exactly like a
    // session that does not exist.
    for (target, op_key, corr_key) in [
        (session.central_session_id.clone(), 0xe725, 0xe726),
        (ended.central_session_id.clone(), 0xe727, 0xe728),
        (uuid_key(0xe7ff).parse()?, 0xe729, 0xe72a),
    ] {
        let fresh = AuthorizeSessionReattachment {
            operation_id: uuid_key(op_key).parse()?,
            central_session_id: target,
            ..issue.clone()
        };
        let reply = call_person_reattach_auth(&mut owner_sock, &org, fresh, corr_key).await?;
        assert_eq!(unwrap_auth_reply(reply, &org)?, hidden);
    }
    assert_eq!(reattach_storage_snapshot(fixture).await?, before_left);
    let claim = reattach_raw(
        &mut sock_b,
        &org,
        first_authorization.clone(),
        "fenced-on-b",
        0xe724,
    )
    .await?;
    assert_eq!(claim, standing_changed);
    assert_eq!(reattach_storage_snapshot(fixture).await?, before_left);

    // 2. The Owner rejoins at a new incarnation: the old grant stays retired.
    join_as_owner(&mut owner_sock, &org, ws.clone(), 0xe730, 0xe731).await?;
    let before_rejoined = reattach_storage_snapshot(fixture).await?;
    let replay = call_person_reattach_auth(&mut owner_sock, &org, issue.clone(), 0xe732).await?;
    assert_eq!(unwrap_auth_reply(replay, &org)?, not_permitted);
    let claim = reattach_raw(
        &mut sock_b,
        &org,
        first_authorization,
        "fenced-on-b",
        0xe734,
    )
    .await?;
    assert_eq!(claim, standing_changed);
    assert_eq!(reattach_storage_snapshot(fixture).await?, before_rejoined);

    // 3. A grant with no recorded incarnation never authorizes.
    let (unpinned, _) = authorize_reattach(
        fixture,
        &mut owner_sock,
        &session.central_session_id,
        &machine_b,
        "fenced-on-b",
        AttachmentGeneration::INITIAL,
        0xe740,
    )
    .await?;
    let cleared = fixture
        .write(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "UPDATE actor_session_reattachment_authorizations \
                          SET authorized_membership_generation = NULL WHERE authorization_id = ?1",
                    args: vec![text(unpinned.as_str())],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await;
    cleared?;
    let before_unpinned = reattach_storage_snapshot(fixture).await?;
    // The Owner, still a member, replays the issuing operation: its retained
    // grant carries no incarnation, so it is refused, not handed back.
    let unpinned_issue = AuthorizeSessionReattachment {
        operation_id: uuid_key(0xe740).parse()?,
        ..issue
    };
    let replay = call_person_reattach_auth(&mut owner_sock, &org, unpinned_issue, 0xe742).await?;
    assert_eq!(unwrap_auth_reply(replay, &org)?, not_permitted);
    assert_eq!(reattach_storage_snapshot(fixture).await?, before_unpinned);
    let claim = reattach_raw(&mut sock_b, &org, unpinned, "fenced-on-b", 0xe744).await?;
    assert_eq!(claim, standing_changed);
    assert_eq!(reattach_storage_snapshot(fixture).await?, before_unpinned);

    // Positive control: a fresh grant under the new incarnation moves the session.
    let (fresh, _) = authorize_reattach(
        fixture,
        &mut owner_sock,
        &session.central_session_id,
        &machine_b,
        "fenced-on-b",
        AttachmentGeneration::INITIAL,
        0xe750,
    )
    .await?;
    let moved = reattach_raw(&mut sock_b, &org, fresh, "fenced-on-b", 0xe754).await?;
    if !matches!(moved, ReattachSessionReply::Reattached { .. }) {
        return Err(format!("expected the fresh grant to reattach, got {moved:?}").into());
    }
    Ok(())
}

/// The Owner adds the fixture member as a second manager, so the Owner may
/// leave without orphaning the workspace.
pub(super) async fn add_second_manager(
    fixture: &impl PortableSessionFixture,
    owner_socket: &mut reqwest_websocket::WebSocket,
    op_key: u32,
    corr_key: u32,
) -> Result<()> {
    let member = Person::member(fixture.organization_id()?.as_str(), fixture.now_seconds())?;
    let body = WorkspaceMembershipRequest::AddMember {
        operation_id: uuid_key(op_key).parse()?,
        workspace_id: fixture.workspace_id()?,
        target_person_id: member.id.parse()?,
        role: WorkspaceRole::WorkspaceManager,
    };
    match membership_call(owner_socket, &fixture.organization_id()?, body, corr_key).await? {
        WorkspaceMembershipReply::Member { .. } => Ok(()),
        other => Err(format!("expected a second manager, got {other:?}").into()),
    }
}
