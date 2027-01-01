//! The post-commit admission wake on the real machine link of each host.
use super::{
    BatchOutcome, JoinRequestDecision, JoinRequestState, OrganizationId, PersonId,
    PersonSessionApprovalOp, PersonSessionApprovalReply, RequestId, Result, SESSION_WORKSPACE,
    SessionActionApprovalOp, SessionActionApprovalRecord, SessionActionApprovalReply,
    SessionApprovalId, StatementBatch, StoreFailure, WebSocket, admission, create_target, decide,
    full_access, machine, pending, request_id, workspace_member_batch,
};
use crate::approval_link_scenarios::{announce_mac_calls, heartbeat, receive_frame, send_frame};
use central_link_protocol::{
    DataFrame, LinkFrame, MacCall, MacCallKind, MacCallReply, SessionAdmissionApprovedReply,
    SessionAdmissionApprovedTarget, TypedCallResult,
};
use reqwest_websocket::CloseCode;

pub async fn check_session_admission_push(
    target: &SessionAdmissionApprovedTarget,
    owner: &PersonId,
    connect: impl AsyncFn() -> Result<WebSocket>,
    apply: impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
    person: impl AsyncFn(PersonSessionApprovalOp) -> Result<PersonSessionApprovalReply>,
    fail_commit: impl AsyncFn(&RequestId) -> Result<()>,
) -> Result<()> {
    assert!(matches!(
        apply(workspace_member_batch(SESSION_WORKSPACE, owner.as_str())).await?,
        BatchOutcome::Applied { .. },
    ));
    let organization = &target.organization_id;

    // The complete earlier Mac capability set still decodes and participates.
    let mut legacy = connect().await?;
    announce_mac_calls(
        &mut legacy,
        vec![
            MacCallKind::DeliverEnding,
            MacCallKind::ApprovalNotice,
            MacCallKind::StartScheduleRun,
            MacCallKind::CreateSession,
        ],
    )
    .await?;
    let old = pending(
        machine(
            &mut legacy,
            organization,
            admission("old-mac-chat", 0xd4_01)?,
        )
        .await?,
    )?;
    let approved = require_decided(
        person(decide(&old.approval_id, 0xd4_02)?).await?,
        &old.approval_id,
        JoinRequestState::Approved,
    )?;
    assert_eq!(
        read_approval(&mut legacy, organization, &old.approval_id).await?,
        approved
    );
    heartbeat(&mut legacy).await?;

    let offline = pending(
        machine(
            &mut legacy,
            organization,
            admission("offline-mac-chat", 0xd4_03)?,
        )
        .await?,
    )?;
    legacy.close(CloseCode::Normal, None).await?;
    let offline_approval = require_decided(
        person(decide(&offline.approval_id, 0xd4_04)?).await?,
        &offline.approval_id,
        JoinRequestState::Approved,
    )?;

    let mut socket = connect().await?;
    announce_mac_calls(&mut socket, vec![MacCallKind::SessionAdmissionApproved]).await?;
    // The wake carries no reconnect debt. The approval itself remains available.
    assert_eq!(
        read_approval(&mut socket, organization, &offline.approval_id).await?,
        offline_approval,
    );
    let raised =
        pending(machine(&mut socket, organization, admission("push-chat", 0xd4_05)?).await?)?;
    let operation_id = request_id(0xd4_06)?;
    let decision = decide(&raised.approval_id, 0xd4_06)?;
    fail_commit(&operation_id).await?;
    assert!(person(decision.clone()).await.is_err());
    assert_eq!(
        read_approval(&mut socket, organization, &raised.approval_id).await?,
        raised
    );
    heartbeat(&mut socket).await?;

    // A successful retry commits. Both the decision and the Mac's read must
    // finish while the Mac still deliberately withholds its acknowledgement.
    let decided = person(decision.clone()).await?;
    let approved = require_decided(
        decided.clone(),
        &raised.approval_id,
        JoinRequestState::Approved,
    )?;
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = receive_frame(&mut socket).await?
    else {
        return Err("the committed admission did not send a Mac call".into());
    };
    let MacCall::SessionAdmissionApproved(envelope) = *request else {
        return Err("the wake was not a session admission approval".into());
    };
    assert_eq!(&envelope.target, target);
    assert_eq!(envelope.body.approval_id, raised.approval_id);
    assert_eq!(
        read_approval(&mut socket, organization, &raised.approval_id).await?,
        approved,
    );
    send_frame(
        &mut socket,
        LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Answered {
                reply: MacCallReply::session_admission_approved(
                    envelope.target,
                    SessionAdmissionApprovedReply::Received {},
                ),
            }),
        }),
    )
    .await?;

    assert_eq!(person(decision).await?, decided);
    heartbeat(&mut socket).await?;

    let full_access = pending(
        machine(
            &mut socket,
            organization,
            full_access(create_target("push-full-access")?, 0xd4_07)?,
        )
        .await?,
    )?;
    require_decided(
        person(decide(&full_access.approval_id, 0xd4_08)?).await?,
        &full_access.approval_id,
        JoinRequestState::Approved,
    )?;
    heartbeat(&mut socket).await?;

    let declined = pending(
        machine(
            &mut socket,
            organization,
            admission("decline-chat", 0xd4_09)?,
        )
        .await?,
    )?;
    require_decided(
        person(PersonSessionApprovalOp::DecideSessionApproval {
            operation_id: request_id(0xd4_0a)?,
            approval_id: declined.approval_id.clone(),
            decision: JoinRequestDecision::Decline,
        })
        .await?,
        &declined.approval_id,
        JoinRequestState::Declined,
    )?;
    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

fn require_decided(
    reply: PersonSessionApprovalReply,
    id: &SessionApprovalId,
    state: JoinRequestState,
) -> Result<SessionActionApprovalRecord> {
    let PersonSessionApprovalReply::Decided { approval } = reply else {
        return Err(format!("expected a decided approval, got {reply:?}").into());
    };
    if &approval.approval_id != id || approval.state != state {
        return Err(format!(
            "expected approval {id:?} in state {state:?}, got {:?} in state {:?}",
            approval.approval_id, approval.state
        )
        .into());
    }
    Ok(*approval)
}

async fn read_approval(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    id: &SessionApprovalId,
) -> Result<SessionActionApprovalRecord> {
    let reply = machine(
        socket,
        organization,
        SessionActionApprovalOp::CheckSessionActionApproval {
            approval_id: id.clone(),
        },
    )
    .await?;
    match reply {
        SessionActionApprovalReply::Status { approval } => Ok(*approval),
        other => Err(format!("expected approval status, got {other:?}").into()),
    }
}

/// Both generations remain live after the decision and a replay.
pub async fn check_change_approval(
    socket: &mut WebSocket,
    target: &central_link_protocol::MachineChangeNoticeTarget,
    version: u16,
    person: impl AsyncFn(PersonSessionApprovalOp) -> Result<PersonSessionApprovalReply>,
) -> Result<()> {
    use central_link_protocol::{MacVocabulary, MachineChangeNoticeReply, MachineChangeTopic};
    let LinkFrame::Data(DataFrame::Welcome {
        machine_id,
        central_vocabulary,
        ..
    }) = receive_frame(socket).await?
    else {
        return Err("missing machine welcome".into());
    };
    if target.machine_id != machine_id
        || central_vocabulary != (version >= 6).then_some(MacVocabulary::CURRENT)
    {
        return Err("unexpected versioned Welcome".into());
    }
    let mut kinds = vec![MacCallKind::SessionAdmissionApproved];
    if version >= 6 {
        kinds.push(MacCallKind::MachineChangeNotice);
    }
    announce_mac_calls(socket, kinds).await?;
    let key = 0xd500 + u64::from(version) * 2;
    let org = &target.organization_id;
    let raised = pending(
        machine(
            socket,
            org,
            admission(&format!("approval-generation-{version}"), key)?,
        )
        .await?,
    )?;
    let decision = decide(&raised.approval_id, key + 1)?;
    let decided = person(decision.clone()).await?;
    let approved = require_decided(
        decided.clone(),
        &raised.approval_id,
        JoinRequestState::Approved,
    )?;
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = receive_frame(socket).await?
    else {
        return Err("missing post-commit approval push".into());
    };
    let reply = match *request {
        MacCall::MachineChangeNotice(call) if version == 6 => {
            if &call.target != target
                || call.body.topic
                    != (MachineChangeTopic::SessionApprovalChanged {
                        approval_id: raised.approval_id.clone(),
                    })
            {
                return Err("wrong V6 approval or target".into());
            }
            MacCallReply::machine_change_notice(call.target, MachineChangeNoticeReply::Received {})
        }
        MacCall::SessionAdmissionApproved(call) if version == 5 => {
            if call.target.organization_id != target.organization_id
                || call.target.machine_id != target.machine_id
                || call.target.enrollment_id != target.enrollment_id
                || call.body.approval_id != raised.approval_id
            {
                return Err("wrong legacy approval or target".into());
            }
            MacCallReply::session_admission_approved(
                call.target,
                SessionAdmissionApprovedReply::Received {},
            )
        }
        _ => return Err("unexpected approval push for negotiated version".into()),
    };
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Answered { reply }),
        }),
    )
    .await?;
    if person(decision).await? != decided
        || read_approval(socket, org, &raised.approval_id).await? != approved
    {
        return Err("replayed approval changed or extra notice preceded readback".into());
    }
    heartbeat(socket).await?;
    Ok(())
}
