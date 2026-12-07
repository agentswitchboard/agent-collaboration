//! A bound session's own calls over its machine link in the portable-session
//! scenarios: board writes and reads, direct mail, deliveries and receipts,
//! and the link and store helpers the scenarios share.
use central_link_protocol::{
    AttachmentGeneration, CorrelationId, DataFrame, DeliveryMessage, LinkFrame, MacCallKind,
    Receipt, ReceiptBatch, ReceiptKind, ReceiptResult, RequestPayload,
};
use central_storage::{SqlValue, Statement};
use reqwest_websocket::WebSocket;
use serde_json::json;
use workspace_ids::{AreaId, MessageId, SessionRef, ThreadId, WorkspaceId};
use workspace_model::{
    Caller, ItemRef, ListCursor, ListOrder, ListQuery, MemberRole, PostScope, Timestamp,
    WorkspaceAnswer, WorkspaceOperation, WorkspaceRequest, WorkspaceResult,
    central_mail::{CentralMailAnswer, CentralMailRequest, CentralMailResult},
};

use super::{BoundSession, MachineHandle, PortableSessionFixture, send_machine_frame, uuid_key};
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{announce_mac_calls, heartbeat, receive_frame},
};

pub async fn workspace_request(
    socket: &mut WebSocket,
    workspace: &WorkspaceId,
    session: &BoundSession,
    operation: WorkspaceOperation,
    key: u32,
) -> Result<workspace_model::WorkspaceReply> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    let request_id = if operation.is_write() {
        Some(uuid_key(key + 1).parse()?)
    } else {
        None
    };
    let payload = WorkspaceRequest {
        request_id,
        workspace_id: Some(workspace.clone()),
        operation,
    };
    let frame = central_link_protocol::LinkRequest::new(
        correlation.clone(),
        Caller::Session(session.address.clone()),
        RequestPayload::Workspace(payload),
    )?
    .with_session_proof(session.proof());
    send_machine_frame(
        socket,
        LinkFrame::Data(DataFrame::Request {
            request: Box::new(frame),
        }),
    )
    .await?;
    loop {
        match receive_frame(socket)
            .await
            .map_err(|e| format!("send_receipt(key={key:#x}) failed: {e}"))?
        {
            LinkFrame::Data(DataFrame::Reply {
                correlation_id,
                result,
            }) if correlation_id == correlation => {
                let central_link_protocol::ReplyPayload::Workspace(reply) = *result else {
                    return Err(format!("expected workspace reply, got {result:?}").into());
                };
                return Ok(reply);
            }
            LinkFrame::Data(DataFrame::Deliver { .. }) => {}
            other => {
                return Err(
                    format!("unexpected frame waiting for workspace reply: {other:?}").into(),
                );
            }
        }
    }
}

pub async fn create_area(
    socket: &mut WebSocket,
    workspace: &WorkspaceId,
    session: &BoundSession,
    name: &str,
    description: &str,
    key: u32,
) -> Result<AreaId> {
    let reply = workspace_request(
        socket,
        workspace,
        session,
        WorkspaceOperation::CreateArea {
            name: name.to_owned().try_into()?,
            description: description.to_owned().try_into()?,
        },
        key,
    )
    .await?;
    match reply.result {
        WorkspaceResult::Done(WorkspaceAnswer::Created {
            item: ItemRef::Area(area_id),
            ..
        }) => Ok(area_id),
        other => Err(format!("expected Created Area, got {other:?}").into()),
    }
}

pub async fn create_thread(
    socket: &mut WebSocket,
    workspace: &WorkspaceId,
    session: &BoundSession,
    area_id: AreaId,
    title: &str,
    body: &str,
    key: u32,
) -> Result<ThreadId> {
    let reply = workspace_request(
        socket,
        workspace,
        session,
        WorkspaceOperation::CreateThread {
            area_id,
            title: title.to_owned().try_into()?,
            body: body.to_owned().try_into()?,
            addressees: Vec::new(),
        },
        key,
    )
    .await?;
    match reply.result {
        WorkspaceResult::Done(WorkspaceAnswer::Created {
            item: ItemRef::Thread(thread_id),
            ..
        }) => Ok(thread_id),
        other => Err(format!("expected Created Thread, got {other:?}").into()),
    }
}

pub async fn join_thread(
    socket: &mut WebSocket,
    workspace: &WorkspaceId,
    session: &BoundSession,
    thread_id: ThreadId,
    role: MemberRole,
    key: u32,
) -> Result<()> {
    let reply = workspace_request(
        socket,
        workspace,
        session,
        WorkspaceOperation::JoinThread { thread_id, role },
        key,
    )
    .await?;
    match reply.result {
        WorkspaceResult::Done(WorkspaceAnswer::Updated { .. }) => Ok(()),
        other => Err(format!("expected Updated JoinThread, got {other:?}").into()),
    }
}

pub async fn thread_post(
    socket: &mut WebSocket,
    workspace: &WorkspaceId,
    session: &BoundSession,
    thread_id: ThreadId,
    body: &str,
    key: u32,
) -> Result<workspace_model::WorkspaceReply> {
    workspace_request(
        socket,
        workspace,
        session,
        WorkspaceOperation::ThreadPost {
            thread_id,
            body: body.to_owned().try_into()?,
            addressees: Vec::new(),
        },
        key,
    )
    .await
}

pub async fn thread_post_count(
    socket: &mut WebSocket,
    workspace: &WorkspaceId,
    session: &BoundSession,
    thread_id: ThreadId,
    key: u32,
) -> Result<usize> {
    let reply = workspace_request(
        socket,
        workspace,
        session,
        WorkspaceOperation::List {
            query: ListQuery::Posts {
                scope: PostScope::Thread { thread_id },
            },
            cursor: ListCursor::start(ListOrder::OldestFirst),
            limit: 50.try_into()?,
        },
        key,
    )
    .await?;
    match reply.result {
        WorkspaceResult::Done(WorkspaceAnswer::Page { items, .. }) => Ok(items.len()),
        other => Err(format!("expected post page, got {other:?}").into()),
    }
}

pub async fn send_direct_mail(
    socket: &mut WebSocket,
    sender: &BoundSession,
    recipient: &SessionRef,
    body: &str,
    sent_at: Timestamp,
    key: u32,
) -> Result<CentralMailResult> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    let request: CentralMailRequest = serde_json::from_value(json!({
        "requestId": uuid_key(key + 1),
        "operation": {
            "kind": "sendMessage",
            "to": recipient,
            "body": body,
            "delivery": "auto",
            "replyTo": null,
            "sentAt": sent_at,
        }
    }))?;
    let frame = central_link_protocol::LinkRequest::new(
        correlation.clone(),
        Caller::Session(sender.address.clone()),
        RequestPayload::Mail(request),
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
        match receive_frame(socket)
            .await
            .map_err(|e| format!("send_receipt(key={key:#x}) failed: {e}"))?
        {
            LinkFrame::Data(DataFrame::Reply {
                correlation_id,
                result,
            }) if correlation_id == correlation => {
                let central_link_protocol::ReplyPayload::Mail(reply) = *result else {
                    return Err(format!("expected mail reply, got {result:?}").into());
                };
                return Ok(reply);
            }
            LinkFrame::Data(DataFrame::Deliver { .. }) => {}
            other => {
                return Err(format!("unexpected frame waiting for mail reply: {other:?}").into());
            }
        }
    }
}

pub async fn queue_direct_mail_id(
    socket: &mut WebSocket,
    sender: &BoundSession,
    recipient: &SessionRef,
    body: &str,
    sent_at: Timestamp,
    key: u32,
) -> Result<MessageId> {
    match send_direct_mail(socket, sender, recipient, body, sent_at, key).await? {
        CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) => Ok(message_id),
        other => Err(format!("expected queued direct mail, got {other:?}").into()),
    }
}

pub async fn receive_delivery(
    socket: &mut WebSocket,
) -> Result<(Box<DeliveryMessage>, Option<AttachmentGeneration>)> {
    let frame = receive_frame(socket)
        .await
        .map_err(|e| format!("receive_delivery failed: {e}"))?;
    let LinkFrame::Data(DataFrame::Deliver {
        message,
        target_generation,
        ..
    }) = frame
    else {
        return Err(format!("expected DataFrame::Deliver, got {frame:?}").into());
    };
    Ok((message, target_generation))
}

pub async fn send_receipt(
    socket: &mut WebSocket,
    message_id: &MessageId,
    kind: ReceiptKind,
    target_generation: Option<AttachmentGeneration>,
    key: u32,
) -> Result<ReceiptResult> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    send_machine_frame(
        socket,
        LinkFrame::Data(DataFrame::Receipts {
            correlation_id: correlation.clone(),
            receipts: ReceiptBatch::new(vec![Receipt {
                message_id: message_id.clone(),
                kind,
                target_generation,
            }])?,
        }),
    )
    .await?;
    loop {
        match receive_frame(socket)
            .await
            .map_err(|e| format!("send_receipt(key={key:#x}) failed: {e}"))?
        {
            LinkFrame::Data(DataFrame::ReceiptResults {
                correlation_id,
                results,
            }) if correlation_id == correlation => {
                let [result] = results.as_slice() else {
                    return Err(format!("expected one receipt result, got {results:?}").into());
                };
                return Ok(*result);
            }
            LinkFrame::Data(DataFrame::Deliver { .. }) => {}
            other => {
                return Err(
                    format!("unexpected frame waiting for receipt result: {other:?}").into(),
                );
            }
        }
    }
}

/// Ensures no stray frames are queued ahead of a Pong on `socket`.
pub async fn assert_no_pending_frames(socket: &mut WebSocket) -> Result<()> {
    heartbeat(socket).await
}

/// Advances Central's clock to `target_seconds` in safe chunks, renewing the
/// given live machine links BEFORE crossing `target_seconds` so no due-alarm
/// delivery frame can race with a renewal reply and no socket ever disconnects.
pub async fn advance_keeping_links_alive(
    fixture: &impl PortableSessionFixture,
    target_seconds: i64,
    links: &mut [(&MachineHandle, &mut WebSocket)],
) -> Result<()> {
    for (machine, socket) in links.iter_mut() {
        let refreshed = fixture.refresh_machine(machine).await?;
        crate::approval_link_scenarios::renew(socket, refreshed).await?;
    }
    while fixture.now_seconds() < target_seconds {
        let remaining = target_seconds - fixture.now_seconds();
        if remaining > 420 {
            fixture.advance(420).await?;
            for (machine, socket) in links.iter_mut() {
                let refreshed = fixture.refresh_machine(machine).await?;
                crate::approval_link_scenarios::renew(socket, refreshed).await?;
            }
        } else {
            fixture.advance(u64::try_from(remaining)?).await?;
        }
    }
    Ok(())
}

pub async fn connect_ready_machine(
    fixture: &impl PortableSessionFixture,
    machine: &MachineHandle,
    capabilities: &[MacCallKind],
) -> Result<WebSocket> {
    let mut socket = fixture
        .connect_machine(&machine.bearer, capabilities)
        .await?;
    if !capabilities.is_empty() {
        announce_mac_calls(&mut socket, capabilities.to_vec()).await?;
    }
    Ok(socket)
}

pub async fn reattach_storage_snapshot(
    fixture: &impl PortableSessionFixture,
) -> Result<Vec<Vec<SqlValue>>> {
    let mut rows = Vec::new();
    for sql in [
        "SELECT central_session_id, launch_machine_id, launch_enrollment_id, launch_agent_session_id, current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation, secret_hash, secret_binding_state, session_state FROM actor_machine_sessions ORDER BY central_session_id",
        "SELECT authorization_id, operation_id, central_session_id, state, consumed_at FROM actor_session_reattachment_authorizations ORDER BY authorization_id",
        "SELECT machine_id, agent_session_id, central_session_id FROM actor_session_address_claims ORDER BY machine_id, agent_session_id",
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
    Ok(rows)
}
