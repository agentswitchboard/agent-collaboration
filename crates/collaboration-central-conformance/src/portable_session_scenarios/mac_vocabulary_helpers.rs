//! Low-level RPC and socket helpers shared across the Mac vocabulary
//! conformance scenarios.

use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, DeliveryMessage, LinkFrame, LinkRequest,
    ReplyPayload, RequestPayload, TokenRenewalResult, TypedCallResult,
    schedule_rpc::{ScheduleCommandRpc, ScheduleSessionCall},
    session_lifecycle_rpc::CloseSessionRpc,
    wake_rpc::WakeSessionCall,
};
use fleet_identity_protocol::{
    CloseFleetSession, CloseFleetSessionReply, CloseSessionTarget, OrganizationId,
    SessionCloseCaller, SessionSecret,
};
use reqwest_websocket::WebSocket;
use serde_json::json;
use workspace_ids::{AutomationId, MessageId, SessionRef};
use workspace_model::{
    Caller, ListCursor, ListOrder, ListQuery, PageLimit, Timestamp, WorkspaceAnswer,
    WorkspaceOperation, WorkspaceRequest, WorkspaceResult,
    central_mail::{MessageBody, MessageOutcome, MessageStatus},
    s4a_wake_wire::WakeOperation,
    s4b_schedule_wire::{ScheduleAnswer, ScheduleOperation, ScheduleResult},
};

use super::{
    super::{BoundSession, call_central, send_machine_frame, uuid_key},
    OldMacReader,
};
use crate::{ConformanceResult as Result, approval_link_scenarios::receive_frame};

pub(super) async fn close_session(
    socket: &mut WebSocket,
    org: &OrganizationId,
    target: &BoundSession,
    key: u32,
) -> Result<()> {
    let closed = call_central::<CloseSessionRpc>(
        socket,
        org.clone(),
        CloseFleetSession {
            caller: SessionCloseCaller::RouterOperator {},
            target: CloseSessionTarget::CentralId {
                session_id: target.central_session_id.clone(),
                attachment_generation: target.generation,
            },
        },
        key,
    )
    .await?;
    let TypedCallResult::Answered { reply } = closed else {
        return Err(format!("close session not answered: {closed:?}").into());
    };
    let envelope = CloseSessionRpc::take_reply(reply).ok_or("close reply variant")?;
    if !matches!(envelope.body, CloseFleetSessionReply::Closed { .. }) {
        return Err(format!("session not closed: {:?}", envelope.body).into());
    }
    Ok(())
}

pub(super) fn wake_send_call(
    sender: &BoundSession,
    target: &SessionRef,
    due: Timestamp,
    op_key: u32,
) -> Result<WakeSessionCall<SessionSecret, WakeOperation>> {
    Ok(WakeSessionCall {
        session_id: sender.central_session_id.clone(),
        secret: sender.secret.clone(),
        input: serde_json::from_value(json!({
            "kind": "send",
            "operationId": uuid_key(op_key),
            "target": target,
            "timing": {"kind": "at", "at": due},
            "expiry": {"kind": "none"},
            "text": "wake closed target",
            "deliveryMode": "queue",
            "onExisting": "refuse"
        }))?,
    })
}

pub(super) fn schedule_create_call(
    sender: &BoundSession,
    target: &SessionRef,
    due: Timestamp,
    op_key: u32,
) -> Result<ScheduleSessionCall<SessionSecret, ScheduleOperation>> {
    Ok(ScheduleSessionCall {
        session_id: sender.central_session_id.clone(),
        secret: sender.secret.clone(),
        input: serde_json::from_value(json!({
            "kind": "create",
            "operationId": uuid_key(op_key),
            "target": target,
            "timing": {"kind": "at", "at": due},
            "endsAt": {"kind": "none"},
            "instruction": "schedule closed target",
            "threadOwnership": "existingSession",
            "runTimeoutSeconds": 60
        }))?,
    })
}

pub(super) async fn create_schedule_on_old(
    reader: &mut OldMacReader,
    org: &OrganizationId,
    sender: &BoundSession,
    target: &SessionRef,
    due: Timestamp,
    key: u32,
) -> Result<AutomationId> {
    let raw = reader
        .call_central::<ScheduleCommandRpc>(
            org.clone(),
            schedule_create_call(sender, target, due, key)?,
            key + 1,
        )
        .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("old Mac schedule create not answered: {raw:?}").into());
    };
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule, .. }) =
        ScheduleCommandRpc::take_reply(reply)
            .ok_or("schedule reply")?
            .body
            .result
    else {
        return Err("old Mac schedule create failed".into());
    };
    Ok(schedule.schedule_id().clone())
}

pub(super) async fn create_schedule_on_new(
    socket: &mut WebSocket,
    org: &OrganizationId,
    sender: &BoundSession,
    target: &SessionRef,
    due: Timestamp,
    key: u32,
) -> Result<AutomationId> {
    let raw = call_central::<ScheduleCommandRpc>(
        socket,
        org.clone(),
        schedule_create_call(sender, target, due, key)?,
        key + 1,
    )
    .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("new Mac schedule create not answered: {raw:?}").into());
    };
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule, .. }) =
        ScheduleCommandRpc::take_reply(reply)
            .ok_or("schedule reply")?
            .body
            .result
    else {
        return Err("new Mac schedule create failed".into());
    };
    Ok(schedule.schedule_id().clone())
}

pub(super) async fn receive_new_delivery_outcome(
    socket: &mut WebSocket,
    expected_message: &MessageId,
) -> Result<MessageOutcome> {
    loop {
        let LinkFrame::Data(DataFrame::Deliver { message, .. }) = receive_frame(socket).await?
        else {
            return Err("expected Deliver frame for DeliveryOutcome on new Mac".into());
        };
        if let DeliveryMessage::System(record) = *message
            && let MessageBody::DeliveryOutcome {
                message_id,
                outcome,
                ..
            } = record.body
            && &message_id == expected_message
        {
            return Ok(outcome);
        }
    }
}

pub(super) async fn query_new_message_status(
    socket: &mut WebSocket,
    sender: &BoundSession,
    message_id: &MessageId,
    key: u32,
) -> Result<MessageStatus> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    let payload = WorkspaceRequest {
        request_id: None,
        workspace_id: None,
        operation: WorkspaceOperation::List {
            query: ListQuery::MessageStatus {
                message_id: message_id.clone(),
            },
            cursor: ListCursor::start(ListOrder::OldestFirst),
            limit: PageLimit::try_from(10)?,
        },
    };
    let frame = LinkRequest::new(
        correlation.clone(),
        Caller::Session(sender.address.clone()),
        RequestPayload::Workspace(payload),
    )?
    .with_session_proof(sender.proof());
    send_machine_frame(
        socket,
        LinkFrame::Data(DataFrame::Request {
            request: Box::new(frame),
        }),
    )
    .await?;
    loop {
        match receive_frame(socket).await? {
            LinkFrame::Data(DataFrame::Reply {
                correlation_id,
                result,
            }) if correlation_id == correlation => {
                let ReplyPayload::Workspace(reply) = *result else {
                    return Err(
                        format!("expected workspace reply on new Mac, got {result:?}").into(),
                    );
                };
                let WorkspaceResult::Done(WorkspaceAnswer::MessageStatus { status }) = reply.result
                else {
                    return Err(format!(
                        "expected MessageStatus on new Mac, got {:?}",
                        reply.result
                    )
                    .into());
                };
                return Ok(status);
            }
            LinkFrame::Data(DataFrame::Deliver { .. }) => {}
            other => {
                return Err(format!(
                    "unexpected frame on new Mac waiting for messageStatus: {other:?}"
                )
                .into());
            }
        }
    }
}

pub(super) async fn renew_new_socket(socket: &mut WebSocket, token: &str, key: u32) -> Result<()> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    send_machine_frame(
        socket,
        LinkFrame::Data(DataFrame::RenewMachineToken {
            correlation_id: correlation.clone(),
            token: token.to_owned().try_into()?,
        }),
    )
    .await?;
    loop {
        match receive_frame(socket).await? {
            LinkFrame::Data(DataFrame::MachineTokenRenewal {
                correlation_id,
                result: TokenRenewalResult::Renewed { .. },
            }) if correlation_id == correlation => return Ok(()),
            LinkFrame::Data(DataFrame::Deliver { .. }) => {}
            other => return Err(format!("expected Renewed on new Mac, got {other:?}").into()),
        }
    }
}
