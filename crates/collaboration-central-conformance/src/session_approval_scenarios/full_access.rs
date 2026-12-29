//! The full-access grant and the shared last millisecond for both approval kinds.
use super::{
    BatchOutcome, JoinRequestResolution, JoinRequestState, OTHER_WORKSPACE, OrganizationId,
    PersonId, PersonSessionApprovalOp, PersonSessionApprovalRefusal, PersonSessionApprovalReply,
    RegisterFleetSessionReply, RegisterFleetSessionRpc, RegisterSessionRefusal, Result,
    SESSION_APPROVAL_LIFETIME_SECONDS, SESSION_WORKSPACE, SessionActionApprovalOp,
    SessionActionApprovalRefusal, SessionActionApprovalReply, SessionApprovalId,
    SessionApprovalPeople, SessionFullAccessTarget, StatementBatch, StoreFailure, WebSocket,
    admission, admitted_register, answer, call, create_target, decide, full_access, machine,
    membership, owner_view, pending, refused_machine, refused_person, request_id,
    workspace_member_batch,
};

/// `session_full_access`: used once for exactly its target by the Mac that
/// raised it; a replay, another target, an unapproved approval, another of the
/// owner's enrolled Macs, or an owner no longer a member is refused, and the
/// pending approval lives exactly 24 hours on Central's clock. `other_machine` is a
/// second Mac the same owner enrolled, allowed to use [`SESSION_WORKSPACE`];
/// `advance` moves Central's one clock; `reconnect` answers a welcomed link
/// for the same Mac and enrollment under a newly granted token.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is one capability the host under test supplies"
)]
pub async fn check_session_full_access(
    socket: &mut WebSocket,
    other_machine: &mut WebSocket,
    organization: &OrganizationId,
    people: &SessionApprovalPeople,
    apply: impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
    person: impl AsyncFn(&PersonId, bool, PersonSessionApprovalOp) -> Result<PersonSessionApprovalReply>,
    advance: impl AsyncFn(std::time::Duration) -> Result<()>,
    reconnect: impl AsyncFn() -> Result<WebSocket>,
) -> Result<()> {
    for who in [&people.owner, &people.member] {
        apply(workspace_member_batch(SESSION_WORKSPACE, who.as_str())).await?;
    }
    let consume_in =
        |workspace: &str, id: &SessionApprovalId, target: SessionFullAccessTarget, op: u64| {
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(
                SessionActionApprovalOp::ConsumeSessionFullAccess {
                    operation_id: request_id(op)?,
                    approval_id: id.clone(),
                    workspace_id: workspace.parse()?,
                    target,
                },
            )
        };
    let consume = |id: &SessionApprovalId, target: SessionFullAccessTarget, op: u64| {
        consume_in(SESSION_WORKSPACE, id, target, op)
    };
    let target = create_target("create-op-1")?;
    let raised =
        pending(machine(socket, organization, full_access(target.clone(), 0xf1_01)?).await?)?;
    let id = raised.approval_id;
    // Unapproved: nothing to use.
    assert_eq!(
        machine(socket, organization, consume(&id, target.clone(), 0xf1_02)?).await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalNotApproved {})
    );
    assert!(matches!(
        person(&people.owner, true, decide(&id, 0xf1_03)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    assert_eq!(
        machine(
            socket,
            organization,
            consume(&id, create_target("create-op-2")?, 0xf1_04)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalTargetMismatch {})
    );
    // The exact target, executing in a workspace the owner did not approve.
    assert_eq!(
        machine(
            socket,
            organization,
            consume_in(OTHER_WORKSPACE, &id, target.clone(), 0xf1_20)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalTargetMismatch {})
    );
    // Another of the owner's Macs, with the exact target, never finds it.
    assert_eq!(
        machine(
            other_machine,
            organization,
            consume(&id, target.clone(), 0xf1_0c)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalNotFound {})
    );
    let SessionActionApprovalReply::Consumed {
        approval_id,
        approved_by_person_id,
        ..
    } = machine(socket, organization, consume(&id, target.clone(), 0xf1_05)?).await?
    else {
        return Err("the approved full access was not used".into());
    };
    assert_eq!(
        (approval_id, approved_by_person_id),
        (id.clone(), people.owner.clone())
    );
    assert_eq!(
        machine(socket, organization, consume(&id, target, 0xf1_06)?).await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalAlreadyConsumed {})
    );
    let unknown: SessionApprovalId = "019f0000-0000-7000-8000-0000000f1fff".parse()?;
    assert_eq!(
        machine(
            socket,
            organization,
            consume(&unknown, create_target("x")?, 0xf1_07)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalNotFound {})
    );

    // An owner removed from the workspace cannot decide it.
    let later = create_target("create-op-3")?;
    let raised =
        pending(machine(socket, organization, full_access(later.clone(), 0xf1_08)?).await?)?;
    apply(membership(&people.owner, false)).await?;
    assert_eq!(
        person(&people.owner, true, decide(&raised.approval_id, 0xf1_0d)?).await?,
        refused_person(PersonSessionApprovalRefusal::NotMember {})
    );
    apply(membership(&people.owner, true)).await?;
    // Restored, they approve it; removed again after approving, it is refused at use.
    assert!(matches!(
        person(&people.owner, true, decide(&raised.approval_id, 0xf1_09)?).await?,
        PersonSessionApprovalReply::Decided { .. }
    ));
    apply(membership(&people.owner, false)).await?;
    assert_eq!(
        machine(
            socket,
            organization,
            consume(&raised.approval_id, later.clone(), 0xf1_0a)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::MachineOwnerNotMember {})
    );
    apply(membership(&people.owner, true)).await?;
    // Restored, the same approval is still usable exactly once.
    assert!(matches!(
        machine(
            socket,
            organization,
            consume(&raised.approval_id, later, 0xf1_0b)?
        )
        .await?,
        SessionActionApprovalReply::Consumed { .. }
    ));

    // Pending requests expire after 24 hours. A late grant has ten minutes for consumption.
    let edge = create_target("create-op-4")?;
    let approved =
        pending(machine(socket, organization, full_access(edge.clone(), 0xf1_0e)?).await?)?;
    let waiting = pending(
        machine(
            socket,
            organization,
            full_access(create_target("create-op-5")?, 0xf1_0f)?,
        )
        .await?,
    )?;
    assert_eq!(
        (approved.expires_at - approved.created_at).num_milliseconds(),
        86_400_000
    );
    let early_chat = "last-millisecond-chat";
    let usable_chat =
        pending(machine(socket, organization, admission(early_chat, 0xf1_22)?).await?)?;
    let usable_target = create_target("last-millisecond-create")?;
    let usable_access = pending(
        machine(
            socket,
            organization,
            full_access(usable_target.clone(), 0xf1_23)?,
        )
        .await?,
    )?;
    // Preserve the last-millisecond success cases and check the late window separately.
    let after_chat = "after-the-original-deadline";
    let after = pending(machine(socket, organization, admission(after_chat, 0xf1_30)?).await?)?;
    let after_target = create_target("late-full-access")?;
    let after_access = pending(
        machine(
            socket,
            organization,
            full_access(after_target.clone(), 0xf1_31)?,
        )
        .await?,
    )?;
    let late_chat = "expiry-chat";
    let late = pending(machine(socket, organization, admission(late_chat, 0xf1_12)?).await?)?;
    advance(std::time::Duration::from_millis(
        u64::try_from(SESSION_APPROVAL_LIFETIME_SECONDS)? * 1000 - 120_000,
    ))
    .await?;
    for (id, op) in [
        (&approved.approval_id, 0xf1_10),
        (&late.approval_id, 0xf1_13),
        (&after.approval_id, 0xf132),
        (&after_access.approval_id, 0xf1_33),
    ] {
        assert!(matches!(
            person(&people.owner, true, decide(id, op)?).await?,
            PersonSessionApprovalReply::Decided { .. }
        ));
    }
    advance(std::time::Duration::from_millis(119_999)).await?;
    let still = owner_view(&person, &people.owner, &waiting.approval_id).await?;
    assert_eq!(still.state, JoinRequestState::Pending);
    for (id, op) in [
        (&usable_chat.approval_id, 0xf1_24),
        (&usable_access.approval_id, 0xf1_25),
    ] {
        assert!(matches!(
            person(&people.owner, true, decide(id, op)?).await?,
            PersonSessionApprovalReply::Decided { .. }
        ));
    }
    let mut fresh = reconnect().await?;
    let on_time = call::<RegisterFleetSessionRpc>(
        &mut fresh,
        organization,
        admitted_register(early_chat, &usable_chat.approval_id)?,
    )
    .await?;
    assert!(matches!(
        answer::<RegisterFleetSessionRpc>(on_time, organization)?,
        RegisterFleetSessionReply::Registered { .. }
    ));
    assert!(matches!(
        machine(
            &mut fresh,
            organization,
            consume(&usable_access.approval_id, usable_target, 0xf1_26)?
        )
        .await?,
        SessionActionApprovalReply::Consumed { .. }
    ));
    advance(std::time::Duration::from_millis(1)).await?;
    assert_eq!(
        owner_view(&person, &people.owner, &waiting.approval_id)
            .await?
            .state,
        JoinRequestState::Expired
    );
    advance(std::time::Duration::from_secs(300)).await?;
    let mut fresh = reconnect().await?;
    assert!(
        matches!(machine(&mut fresh,organization,admission(after_chat,0xf1_34)?).await?,SessionActionApprovalReply::Status{approval} if approval.approval_id==after.approval_id)
    );
    let used = call::<RegisterFleetSessionRpc>(
        &mut fresh,
        organization,
        admitted_register(after_chat, &after.approval_id)?,
    )
    .await?;
    assert!(matches!(
        answer::<RegisterFleetSessionRpc>(used, organization)?,
        RegisterFleetSessionReply::Registered { .. }
    ));
    assert!(matches!(
        machine(
            &mut fresh,
            organization,
            consume(&after_access.approval_id, after_target, 0xf1_35)?
        )
        .await?,
        SessionActionApprovalReply::Consumed { .. }
    ));
    advance(std::time::Duration::from_secs(180)).await?;
    let mut fresh = reconnect().await?;
    let registered = call::<RegisterFleetSessionRpc>(
        &mut fresh,
        organization,
        admitted_register(late_chat, &late.approval_id)?,
    )
    .await?;
    assert_eq!(
        answer::<RegisterFleetSessionRpc>(registered, organization)?,
        RegisterFleetSessionReply::Refused {
            reason: RegisterSessionRefusal::AdmissionApprovalNotUsable {}
        }
    );
    let next = pending(machine(&mut fresh, organization, admission(late_chat, 0xf1_21)?).await?)?;
    assert_ne!(next.approval_id, late.approval_id);
    let SessionActionApprovalReply::Status { approval: expired } = machine(
        &mut fresh,
        organization,
        SessionActionApprovalOp::CheckSessionActionApproval {
            approval_id: waiting.approval_id,
        },
    )
    .await?
    else {
        return Err("the expired full-access approval was not readable".into());
    };
    assert_eq!(
        (expired.state, expired.resolution_reason),
        (
            JoinRequestState::Expired,
            Some(JoinRequestResolution::Expired)
        )
    );
    assert_eq!(
        machine(
            &mut fresh,
            organization,
            consume(&approved.approval_id, edge, 0xf1_11)?
        )
        .await?,
        refused_machine(SessionActionApprovalRefusal::ApprovalExpired {})
    );
    Ok(())
}
