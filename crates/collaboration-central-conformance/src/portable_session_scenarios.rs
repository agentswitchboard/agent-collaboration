//! Dual-host real-link conformance scenarios for D111 Option A portable
//! Central sessions: Owner authorization, recovery after enrollment loss,
//! persistent store reopen, confirmed-write & ABA fencing, live delivery to
//! already-connected destination `B` (DM, S4a wake, S4b schedule, board
//! notice), and 3-route A/B/C parent approval custody.
use std::future::Future;

use central_link_protocol::{
    AttachmentGeneration, CentralCallReply, CentralLinkRpc, CorrelationId, DataFrame,
    DeliveryMessage, FrameDirection, LinkFrame, MacCallKind, Receipt, ReceiptBatch, ReceiptKind,
    ReceiptResult, RequestPayload, SessionRequestProof, TypedCallResult, decode_text, encode_text,
    session_lifecycle_rpc::{
        AuthorizeSessionReattachmentRpc, EndFleetSessionRpc, ReattachSessionRpc,
        RegisterFleetSessionRpc,
    },
};
use central_storage::{ReadOutcome, SqlValue, Statement};
use fleet_identity_protocol::{
    AuthorizeSessionReattachment, AuthorizeSessionReattachmentReply, EndFleetSession,
    EndFleetSessionReply, EndSessionTarget, EnrollmentId, OrganizationId, PresentedSessionSecret,
    ReattachSession, ReattachSessionReply, ReattachmentAuthorizationId, RegisterFleetSession,
    RegisterFleetSessionReply, RegisterMode, RouterEndCause, SessionCreator, SessionKind,
    SessionSecret,
};
use fleet_rpc::Envelope;
use futures_util::SinkExt;
use reqwest_websocket::{Message, WebSocket};
use serde_json::json;
use workspace_ids::{
    AreaId, CentralSessionId, MachineId, MessageId, SessionRef, ThreadId, WorkspaceId,
};
use workspace_model::{
    Caller, ItemRef, ListCursor, ListOrder, ListQuery, MemberRole, PostScope, Timestamp,
    WorkspaceAnswer, WorkspaceOperation, WorkspaceRequest, WorkspaceResult,
    central_mail::{CentralMailAnswer, CentralMailRequest, CentralMailResult},
};

use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{announce_mac_calls, heartbeat, receive_frame},
    fixture_link_reader::read_fixture_frame,
    signin_fixtures::{OWNER, Person},
};

pub mod authority_and_reopen;
pub mod fencing_and_aba;
pub mod large_backlog_move;
pub mod live_delivery_b;
pub mod lost_reply_recovery;
pub mod parent_approval_move;
pub mod post_issuance_standing;
pub mod starting_schedule_and_backlog;

pub const MACHINE_B: &str = "019f0000-0000-7000-8000-00000000d112";
pub const MACHINE_C: &str = "019f0000-0000-7000-8000-00000000d113";
pub const MACHINE_NO_ALLOWANCE: &str = "019f0000-0000-7000-8000-00000000d114";

#[derive(Clone, Debug)]
pub struct MachineHandle {
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
    pub bearer: String,
}

#[derive(Clone, Debug)]
pub struct BoundSession {
    pub central_session_id: CentralSessionId,
    pub address: SessionRef,
    pub enrollment_id: EnrollmentId,
    pub generation: AttachmentGeneration,
    pub secret: SessionSecret,
}

impl BoundSession {
    pub fn proof(&self) -> SessionRequestProof {
        SessionRequestProof {
            central_session_id: self.central_session_id.clone(),
            secret: self.secret.clone(),
        }
    }
}

pub trait PortableSessionFixture {
    fn organization_id(&self) -> Result<OrganizationId>;
    fn workspace_id(&self) -> Result<WorkspaceId>;
    fn machine_a(&self) -> Result<MachineHandle>;
    fn now_seconds(&self) -> i64;
    fn advance(&self, seconds: u64) -> impl Future<Output = Result<()>>;
    fn observe_due_alarm(&self) -> impl Future<Output = Result<()>>;

    fn enroll_machine(
        &self,
        machine_id: &str,
        request_id: &str,
        allow_workspace: bool,
    ) -> impl Future<Output = Result<MachineHandle>>;

    fn supersede_machine(
        &self,
        machine_id: &str,
        request_id: &str,
    ) -> impl Future<Output = Result<MachineHandle>>;

    fn refresh_machine(&self, machine: &MachineHandle) -> impl Future<Output = Result<String>>;

    fn connect_machine(
        &self,
        bearer: &str,
        capabilities: &[MacCallKind],
    ) -> impl Future<Output = Result<WebSocket>>;

    fn publish_floors(
        &self,
        organization_revision: i64,
        person_id: &str,
        person_revision: i64,
        standing: &str,
    ) -> impl Future<Output = Result<()>>;

    fn connect_person(
        &self,
        person: &Person,
        snapshot_seconds: i64,
        session_seconds: i64,
    ) -> impl Future<Output = Result<WebSocket>>;

    fn read(&self, statement: Statement) -> impl Future<Output = Result<ReadOutcome>>;
    fn read_workspace(&self, statement: Statement) -> impl Future<Output = Result<ReadOutcome>>;
    fn reopen_store(&mut self) -> impl Future<Output = Result<()>>;
    fn hold_central(&self, point: &'static str) -> impl Future<Output = Result<()>>;
    fn until_held_central(&self, point: &'static str) -> impl Future<Output = Result<()>>;
    fn release_central(&self, point: &'static str) -> impl Future<Output = Result<()>>;
}

pub fn uuid_key(suffix: u32) -> String {
    format!("019f0000-0000-7000-8000-{suffix:012x}")
}

pub fn utc(seconds: i64) -> Result<Timestamp> {
    Timestamp::from_timestamp(seconds, 0)
        .ok_or_else(|| format!("timestamp {seconds} outside range").into())
}

pub fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

pub fn owner_with_fresh_2fa(organization: &OrganizationId, now_seconds: i64) -> Result<Person> {
    let mut person = Person::owner(organization.as_str(), now_seconds)?;
    person.second_factor_at = Some(now_seconds - 5);
    Ok(person)
}

pub fn owner_without_2fa(organization: &OrganizationId, now_seconds: i64) -> Result<Person> {
    let mut person = Person::owner(organization.as_str(), now_seconds)?;
    person.second_factor_at = None;
    Ok(person)
}

pub fn member_with_fresh_2fa(organization: &OrganizationId, now_seconds: i64) -> Result<Person> {
    let mut person = Person::member(organization.as_str(), now_seconds)?;
    person.second_factor_at = Some(now_seconds - 5);
    Ok(person)
}

pub async fn install_owner_and_member_floors(
    fixture: &impl PortableSessionFixture,
    _organization_revision: i64,
    _person_revision: i64,
) -> Result<()> {
    let owner = Person::owner(fixture.organization_id()?.as_str(), fixture.now_seconds())?;
    let member = Person::member(fixture.organization_id()?.as_str(), fixture.now_seconds())?;
    fixture
        .publish_floors(owner.organization_revision, OWNER, owner.revision, "active")
        .await?;
    fixture
        .publish_floors(
            member.organization_revision,
            &member.id,
            member.revision,
            "active",
        )
        .await?;
    Ok(())
}

pub async fn send_machine_frame(socket: &mut WebSocket, frame: LinkFrame) -> Result<()> {
    socket
        .send(Message::Text(encode_text(
            &frame,
            FrameDirection::ToCentral,
        )?))
        .await?;
    Ok(())
}

pub async fn call_central<Call: CentralLinkRpc>(
    socket: &mut WebSocket,
    target: Call::Target,
    body: Call::Request,
    key: u32,
) -> Result<TypedCallResult<CentralCallReply>> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    send_machine_frame(
        socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation.clone(),
            request: Box::new(Call::request(Envelope { target, body })),
        }),
    )
    .await?;
    loop {
        match receive_frame(socket)
            .await
            .map_err(|e| format!("send_receipt(key={key:#x}) failed: {e}"))?
        {
            LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id,
                result,
            }) if correlation_id == correlation => return Ok(*result),
            LinkFrame::Data(DataFrame::Deliver { .. }) => {}
            other => return Err(format!("unexpected frame waiting for reply: {other:?}").into()),
        }
    }
}

pub async fn call_person_reattach_auth(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    request: AuthorizeSessionReattachment,
    key: u32,
) -> Result<TypedCallResult<CentralCallReply>> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: correlation.clone(),
        request: Box::new(AuthorizeSessionReattachmentRpc::request(Envelope {
            target: organization.clone(),
            body: request,
        })),
    });
    socket
        .send(Message::Text(encode_text(
            &frame,
            FrameDirection::ToCentral,
        )?))
        .await?;
    let next = read_fixture_frame(socket, "person reattach auth reply")
        .await?
        .ok_or("person socket closed before reattach auth reply")??;
    let Message::Text(wire) = next else {
        return Err(format!("expected text person reply, got {next:?}").into());
    };
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = decode_text(&wire, FrameDirection::ToRouter)?
    else {
        return Err(format!("unexpected person reply wire: {wire}").into());
    };
    if correlation_id != correlation {
        return Err("person reply correlation mismatch".into());
    }
    Ok(*result)
}

pub fn unwrap_auth_reply(
    result: TypedCallResult<CentralCallReply>,
    organization: &OrganizationId,
) -> Result<AuthorizeSessionReattachmentReply> {
    let TypedCallResult::Answered { reply } = result else {
        return Err(format!("expected answered auth reply, got {result:?}").into());
    };
    let Some(envelope) = AuthorizeSessionReattachmentRpc::take_reply(reply) else {
        return Err("unexpected central call reply variant for auth".into());
    };
    if &envelope.target != organization {
        return Err("auth reply targeted another organization".into());
    }
    Ok(envelope.body)
}

pub async fn authorize_reattach(
    fixture: &impl PortableSessionFixture,
    owner_socket: &mut WebSocket,
    central_session_id: &CentralSessionId,
    target_machine: &MachineHandle,
    target_agent_session: &str,
    expected_generation: AttachmentGeneration,
    key: u32,
) -> Result<(ReattachmentAuthorizationId, i64)> {
    let organization = fixture.organization_id()?;
    let request = AuthorizeSessionReattachment {
        operation_id: uuid_key(key).parse()?,
        central_session_id: central_session_id.clone(),
        target_machine_id: target_machine.machine_id.clone(),
        target_enrollment_id: target_machine.enrollment_id.clone(),
        target_agent_session_id: target_agent_session.parse()?,
        expected_attachment_generation: expected_generation,
    };
    let raw = call_person_reattach_auth(owner_socket, &organization, request, key + 1).await?;
    match unwrap_auth_reply(raw, &organization)? {
        AuthorizeSessionReattachmentReply::Authorized {
            authorization_id,
            valid_until_millis,
            ..
        } => Ok((authorization_id, valid_until_millis.0)),
        other @ AuthorizeSessionReattachmentReply::Refused { .. } => {
            Err(format!("expected Authorized reply, got {other:?}").into())
        }
    }
}

pub async fn reattach_raw(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    authorization_id: ReattachmentAuthorizationId,
    target_agent_session: &str,
    key: u32,
) -> Result<ReattachSessionReply> {
    let raw = call_central::<ReattachSessionRpc>(
        socket,
        organization.clone(),
        ReattachSession {
            authorization_id,
            target_agent_session_id: target_agent_session.parse()?,
        },
        key,
    )
    .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("expected answered reattach reply, got {raw:?}").into());
    };
    let Some(envelope) = ReattachSessionRpc::take_reply(reply) else {
        return Err("unexpected central call reply variant for reattach".into());
    };
    Ok(envelope.body)
}

pub async fn reattach_raw_capturing(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    authorization_id: ReattachmentAuthorizationId,
    target_agent_session: &str,
    key: u32,
) -> Result<(ReattachSessionReply, Vec<LinkFrame>)> {
    let correlation: CorrelationId = uuid_key(key).parse()?;
    send_machine_frame(
        socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation.clone(),
            request: Box::new(ReattachSessionRpc::request(Envelope {
                target: organization.clone(),
                body: ReattachSession {
                    authorization_id,
                    target_agent_session_id: target_agent_session.parse()?,
                },
            })),
        }),
    )
    .await?;
    let mut captured = Vec::new();
    let raw = loop {
        match receive_frame(socket)
            .await
            .map_err(|e| format!("reattach_raw_capturing failed: {e}"))?
        {
            LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id,
                result,
            }) if correlation_id == correlation => break *result,
            frame @ LinkFrame::Data(DataFrame::Deliver { .. } | DataFrame::CallMac { .. }) => {
                captured.push(frame);
            }
            other => {
                return Err(
                    format!("unexpected frame waiting for reattach reply: {other:?}").into(),
                );
            }
        }
    };
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("expected answered reattach reply, got {raw:?}").into());
    };
    let Some(envelope) = ReattachSessionRpc::take_reply(reply) else {
        return Err("unexpected central call reply variant for reattach".into());
    };
    Ok((envelope.body, captured))
}

pub async fn reattach_and_bind_capturing(
    fixture: &impl PortableSessionFixture,
    owner_socket: &mut WebSocket,
    target_socket: &mut WebSocket,
    session: &BoundSession,
    target_machine: &MachineHandle,
    target_agent_session: &str,
    key: u32,
) -> Result<(BoundSession, Vec<LinkFrame>)> {
    let (auth_id, _) = authorize_reattach(
        fixture,
        owner_socket,
        &session.central_session_id,
        target_machine,
        target_agent_session,
        session.generation,
        key,
    )
    .await?;
    let (reply, captured) = reattach_raw_capturing(
        target_socket,
        &fixture.organization_id()?,
        auth_id,
        target_agent_session,
        key + 2,
    )
    .await?;
    match reply {
        ReattachSessionReply::Reattached {
            central_session_id,
            address,
            enrollment_id,
            attachment_generation,
            secret,
        } => Ok((
            BoundSession {
                central_session_id,
                address,
                enrollment_id,
                generation: attachment_generation,
                secret,
            },
            captured,
        )),
        other @ ReattachSessionReply::Refused { .. } => {
            Err(format!("expected Reattached reply, got {other:?}").into())
        }
    }
}

pub async fn reattach_and_bind(
    fixture: &impl PortableSessionFixture,
    owner_socket: &mut WebSocket,
    target_socket: &mut WebSocket,
    session: &BoundSession,
    target_machine: &MachineHandle,
    target_agent_session: &str,
    key: u32,
) -> Result<BoundSession> {
    let (bound, _) = reattach_and_bind_capturing(
        fixture,
        owner_socket,
        target_socket,
        session,
        target_machine,
        target_agent_session,
        key,
    )
    .await?;
    Ok(bound)
}

pub async fn register_ordinary(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    machine: &MachineHandle,
    agent_session: &str,
    key: u32,
) -> Result<BoundSession> {
    let raw = call_central::<RegisterFleetSessionRpc>(
        socket,
        organization.clone(),
        RegisterFleetSession {
            agent_session_id: agent_session.parse()?,
            workspace_id: Some(workspace.clone()),
            agent_program: fleet_identity_protocol::HarnessKind::Codex,
            session_kind: SessionKind::Ordinary {},
            creator: SessionCreator::RouterOperator {},
            mode: RegisterMode::Initial {},
        },
        key,
    )
    .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("expected answered register reply, got {raw:?}").into());
    };
    let Some(envelope) = RegisterFleetSessionRpc::take_reply(reply) else {
        return Err("unexpected register reply variant".into());
    };
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        secret,
    } = envelope.body
    else {
        return Err(format!("register refused: {:?}", envelope.body).into());
    };
    Ok(BoundSession {
        central_session_id,
        address,
        enrollment_id: machine.enrollment_id.clone(),
        generation: AttachmentGeneration::INITIAL,
        secret,
    })
}

pub async fn register_delegate(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    machine: &MachineHandle,
    agent_session: &str,
    parent: &BoundSession,
    key: u32,
) -> Result<BoundSession> {
    let raw = call_central::<RegisterFleetSessionRpc>(
        socket,
        organization.clone(),
        RegisterFleetSession {
            agent_session_id: agent_session.parse()?,
            workspace_id: Some(workspace.clone()),
            agent_program: fleet_identity_protocol::HarnessKind::Codex,
            session_kind: SessionKind::Delegate {
                parent: parent.central_session_id.clone(),
            },
            creator: SessionCreator::Session {
                session_id: parent.central_session_id.clone(),
                presented: PresentedSessionSecret::Secret {
                    secret: parent.secret.clone(),
                },
            },
            mode: RegisterMode::Initial {},
        },
        key,
    )
    .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("expected answered delegate register, got {raw:?}").into());
    };
    let Some(envelope) = RegisterFleetSessionRpc::take_reply(reply) else {
        return Err("unexpected delegate register variant".into());
    };
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        secret,
    } = envelope.body
    else {
        return Err(format!("delegate register refused: {:?}", envelope.body).into());
    };
    Ok(BoundSession {
        central_session_id,
        address,
        enrollment_id: machine.enrollment_id.clone(),
        generation: AttachmentGeneration::INITIAL,
        secret,
    })
}

pub async fn end_session(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    target: EndSessionTarget,
    key: u32,
) -> Result<EndFleetSessionReply> {
    let raw = call_central::<EndFleetSessionRpc>(
        socket,
        organization.clone(),
        EndFleetSession {
            target,
            cause: RouterEndCause::EndedForGood {},
        },
        key,
    )
    .await?;
    let TypedCallResult::Answered { reply } = raw else {
        return Err(format!("expected answered end reply, got {raw:?}").into());
    };
    let Some(envelope) = EndFleetSessionRpc::take_reply(reply) else {
        return Err("unexpected end reply variant".into());
    };
    Ok(envelope.body)
}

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
