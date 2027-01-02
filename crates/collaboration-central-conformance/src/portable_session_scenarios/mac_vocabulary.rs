//! Dual-host conformance proof for Mac vocabulary downgrade (T-0225).
//!
//! `OldMacReader` models a `v0.1.256` Mac: every incoming Central JSON frame is
//! checked against the stored `mac-vocabulary-0.json` schema before decoding,
//! and any frame rejected by that schema closes the physical WebSocket
//! (`link_driver_receive.rs`: `Err(_) => SocketReceive::Close`).

#[path = "mac_vocabulary_header_table.rs"]
pub mod header_table;
#[path = "mac_vocabulary_helpers.rs"]
mod helpers;
#[path = "mac_vocabulary_tool_request.rs"]
mod tool_request;
#[path = "mac_vocabulary_two_mac.rs"]
mod two_mac;
#[path = "mac_vocabulary_v0_calls.rs"]
mod v0_calls;

use std::path::Path;

use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, CorrelationId, DataFrame, DeliveryMessage, FrameDirection,
    LinkFrame, LinkRequest, ReplyPayload, RequestPayload, TokenRenewalResult, TypedCallResult,
    decode_text, schedule_rpc::ScheduleCommandRpc, session_lifecycle_rpc::RegisterFleetSessionRpc,
    wake_rpc::WakeCommandRpc,
};
use fleet_identity_protocol::{
    AttachmentGeneration, HarnessKind, OrganizationId, RegisterFleetSession,
    RegisterFleetSessionReply, RegisterMode, SessionCreator, SessionKind,
};
use fleet_rpc::Envelope;
use reqwest_websocket::{CloseCode, Message, WebSocket};
use serde_json::json;
use workspace_ids::{MessageId, SessionRef, WorkspaceId};
use workspace_model::{
    Caller, ListCursor, ListOrder, ListQuery, PageLimit, Timestamp, WorkspaceAnswer,
    WorkspaceOperation, WorkspaceRequest, WorkspaceResult,
    central_mail::{
        CentralMailRefusal, CentralMailRequest, CentralMailResult, MessageBody, MessageOutcome,
        MessageStatus,
    },
    s4a_wake_wire::{WakeErrorCode, WakeResult},
    s4b_schedule_wire::{ScheduleErrorCode, ScheduleResult},
};

use self::helpers::{close_session, schedule_create_call, wake_send_call};
pub use self::tool_request::run_two_mac_tool_request_scenario;
pub use self::two_mac::run_two_mac_vocabulary_scenario;
pub use self::v0_calls::run_mac_without_vocabulary_header_closes_reopens_and_lists_closed;
use super::{
    BoundSession, MACHINE_B, MachineHandle, PortableSessionFixture, register_ordinary,
    send_machine_frame, utc, uuid_key,
};
use crate::{ConformanceResult as Result, fixture_link_reader::read_fixture_frame};

/// A `v0.1.256` Mac reader backed by `snapshots/mac-vocabulary-0.json`.
/// Any frame not accepted by the stored schema closes the WebSocket immediately.
pub struct OldMacReader {
    socket: Option<WebSocket>,
    validator: jsonschema::Validator,
    dropped: bool,
}

impl OldMacReader {
    pub fn new(socket: WebSocket) -> Result<Self> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../central-link-protocol/snapshots/mac-vocabulary-0.json");
        let raw = std::fs::read_to_string(&path).map_err(|error| {
            format!(
                "missing v0.1.256 schema snapshot at {}: {error}",
                path.display()
            )
        })?;
        let schema: serde_json::Value = serde_json::from_str(&raw)?;
        let validator = jsonschema::validator_for(&schema)
            .map_err(|error| format!("invalid mac-vocabulary-0.json schema: {error}"))?;
        Ok(Self {
            socket: Some(socket),
            validator,
            dropped: false,
        })
    }

    pub fn is_dropped(&self) -> bool {
        self.dropped
    }

    pub async fn send(&mut self, frame: LinkFrame) -> Result<()> {
        let socket = self
            .socket
            .as_mut()
            .ok_or("old Mac socket already dropped")?;
        send_machine_frame(socket, frame).await
    }

    pub async fn receive(&mut self) -> Result<LinkFrame> {
        let socket = self
            .socket
            .as_mut()
            .ok_or("old Mac socket already dropped")?;
        let message = read_fixture_frame(socket, "old Mac link frame")
            .await?
            .ok_or("old Mac socket ended before receiving a frame")??;
        let Message::Text(text) = message else {
            return Err(format!("expected text frame on old Mac link, got {message:?}").into());
        };
        if text == "pong" {
            return Ok(LinkFrame::Pong);
        }
        let parsed: serde_json::Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => {
                self.drop_link().await;
                return Err(format!("old Mac dropped link on invalid JSON: {error}").into());
            }
        };
        if let Err(error) = self.validator.validate(&parsed) {
            self.drop_link().await;
            return Err(format!(
                "old 0.1.256 Mac dropped link on unreadable frame ({error}): {text}"
            )
            .into());
        }
        match decode_text(&text, FrameDirection::ToRouter) {
            Ok(frame) => Ok(frame),
            Err(error) => {
                self.drop_link().await;
                Err(format!("old Mac dropped link on decode error ({error}): {text}").into())
            }
        }
    }

    async fn drop_link(&mut self) {
        self.dropped = true;
        if let Some(socket) = self.socket.take() {
            let _ = socket
                .close(CloseCode::Policy, Some("unreadable frame for v0.1.256"))
                .await;
        }
    }

    pub async fn heartbeat(&mut self) -> Result<()> {
        self.send(LinkFrame::Ping).await?;
        loop {
            match self.receive().await? {
                LinkFrame::Pong => return Ok(()),
                LinkFrame::Data(DataFrame::Deliver { .. }) => {}
                other => return Err(format!("expected Pong on old Mac, got {other:?}").into()),
            }
        }
    }

    pub async fn renew(&mut self, token: &str, key: u32) -> Result<()> {
        let correlation: CorrelationId = uuid_key(key).parse()?;
        self.send(LinkFrame::Data(DataFrame::RenewMachineToken {
            correlation_id: correlation.clone(),
            token: token.to_owned().try_into()?,
        }))
        .await?;
        loop {
            match self.receive().await? {
                LinkFrame::Data(DataFrame::MachineTokenRenewal {
                    correlation_id,
                    result: TokenRenewalResult::Renewed { .. },
                }) if correlation_id == correlation => return Ok(()),
                LinkFrame::Data(DataFrame::Deliver { .. }) => {}
                other => return Err(format!("expected Renewed on old Mac, got {other:?}").into()),
            }
        }
    }

    pub async fn register_ordinary(
        &mut self,
        organization: &OrganizationId,
        workspace: &WorkspaceId,
        machine: &MachineHandle,
        agent_session: &str,
        key: u32,
    ) -> Result<BoundSession> {
        let raw = self
            .call_central::<RegisterFleetSessionRpc>(
                organization.clone(),
                RegisterFleetSession {
                    agent_session_id: agent_session.parse()?,
                    workspace_id: Some(workspace.clone()),
                    agent_program: HarnessKind::Codex,
                    session_kind: SessionKind::Ordinary {},
                    creator: SessionCreator::RouterOperator {},
                    mode: RegisterMode::Initial {},
                    title: None,
                    working_folder: None,
                    summary: None,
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
            return Err(format!("expected Registered, got {:?}", envelope.body).into());
        };
        Ok(BoundSession {
            central_session_id,
            address,
            enrollment_id: machine.enrollment_id.clone(),
            generation: AttachmentGeneration::INITIAL,
            secret,
        })
    }

    pub async fn call_central<Call: CentralLinkRpc>(
        &mut self,
        target: Call::Target,
        body: Call::Request,
        key: u32,
    ) -> Result<TypedCallResult<CentralCallReply>> {
        let correlation: CorrelationId = uuid_key(key).parse()?;
        self.send(LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation.clone(),
            request: Box::new(Call::request(Envelope { target, body })),
        }))
        .await?;
        loop {
            match self.receive().await? {
                LinkFrame::Data(DataFrame::CentralCallReply {
                    correlation_id,
                    result,
                }) if correlation_id == correlation => return Ok(*result),
                LinkFrame::Data(DataFrame::Deliver { .. }) => {}
                other => {
                    return Err(format!(
                        "unexpected frame on old Mac waiting for typed reply: {other:?}"
                    )
                    .into());
                }
            }
        }
    }

    pub async fn send_direct_mail(
        &mut self,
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
        let frame = LinkRequest::new(
            correlation.clone(),
            Caller::Session(sender.address.clone()),
            RequestPayload::Mail(request),
        )?
        .with_session_proof(sender.proof());
        self.send(LinkFrame::Data(DataFrame::Request {
            request: Box::new(frame),
        }))
        .await?;
        loop {
            match self.receive().await? {
                LinkFrame::Data(DataFrame::Reply {
                    correlation_id,
                    result,
                }) if correlation_id == correlation => {
                    let ReplyPayload::Mail(reply) = *result else {
                        return Err(format!("expected mail reply, got {result:?}").into());
                    };
                    return Ok(reply);
                }
                LinkFrame::Data(DataFrame::Deliver { .. }) => {}
                other => {
                    return Err(format!(
                        "unexpected frame on old Mac waiting for mail reply: {other:?}"
                    )
                    .into());
                }
            }
        }
    }

    pub async fn query_message_status(
        &mut self,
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
        self.send(LinkFrame::Data(DataFrame::Request {
            request: Box::new(frame),
        }))
        .await?;
        loop {
            match self.receive().await? {
                LinkFrame::Data(DataFrame::Reply {
                    correlation_id,
                    result,
                }) if correlation_id == correlation => {
                    let ReplyPayload::Workspace(reply) = *result else {
                        return Err(format!("expected workspace reply, got {result:?}").into());
                    };
                    let WorkspaceResult::Done(WorkspaceAnswer::MessageStatus { status }) =
                        reply.result
                    else {
                        return Err(format!(
                            "expected MessageStatus answer, got {:?}",
                            reply.result
                        )
                        .into());
                    };
                    return Ok(status);
                }
                LinkFrame::Data(DataFrame::Deliver { .. }) => {}
                other => {
                    return Err(format!(
                        "unexpected frame on old Mac waiting for messageStatus: {other:?}"
                    )
                    .into());
                }
            }
        }
    }

    pub async fn receive_delivery_outcome(
        &mut self,
        expected_message: &MessageId,
    ) -> Result<MessageOutcome> {
        loop {
            let LinkFrame::Data(DataFrame::Deliver { message, .. }) = self.receive().await? else {
                return Err("expected Deliver frame for DeliveryOutcome on old Mac".into());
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
}

/// Red-first check: a `0.1.256` Mac (no vocabulary header, reading against
/// `mac-vocabulary-0.json`) sends a message, wake, and schedule to a session
/// closed by a newer Mac. Fails red on unchanged Central; passes green after
/// T-0225.
pub async fn run_old_mac_closed_session_probes(
    fixture: &impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let workspace = fixture.workspace_id()?;
    let new_mac = fixture.machine_a()?;
    let old_mac = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf201), true)
        .await?;

    let mut new_socket = fixture.connect_machine(&new_mac.bearer, &[]).await?;
    let target = register_ordinary(
        &mut new_socket,
        &org,
        &workspace,
        &new_mac,
        "vocab-closed-target",
        0xf210,
    )
    .await?;
    close_session(&mut new_socket, &org, &target, 0xf215).await?;

    let now = utc(fixture.now_seconds())?;
    let due = utc((fixture.now_seconds().div_euclid(300) + 1) * 300)?;
    let mut old_reader = OldMacReader::new(
        fixture
            .connect_machine_with_headers(&old_mac.bearer, &[])
            .await?,
    )?;
    let sender = old_reader
        .register_ordinary(&org, &workspace, &old_mac, "vocab-old-sender", 0xf220)
        .await?;

    let mut drops = Vec::new();
    match old_reader
        .send_direct_mail(&sender, &target.address, "hello closed", now, 0xf230)
        .await
    {
        Ok(CentralMailResult::Refused(CentralMailRefusal::UnknownSession { target: got }))
            if got == target.address => {}
        Ok(other) => {
            return Err(format!("old Mac expected UnknownSession for mail, got {other:?}").into());
        }
        Err(error) => {
            drops.push(format!("message: {error}"));
            old_reader = OldMacReader::new(
                fixture
                    .connect_machine_with_headers(&old_mac.bearer, &[])
                    .await?,
            )?;
        }
    }

    match old_reader
        .call_central::<WakeCommandRpc>(
            org.clone(),
            wake_send_call(&sender, &target.address, due, 0xf240)?,
            0xf241,
        )
        .await
    {
        Ok(TypedCallResult::Answered { reply }) => {
            let envelope = WakeCommandRpc::take_reply(reply).ok_or("wake reply variant")?;
            if !matches!(
                envelope.body.result,
                WakeResult::Failed(error) if error.code == WakeErrorCode::RecipientSessionMissing
            ) {
                return Err("old Mac expected RecipientSessionMissing for wake".into());
            }
        }
        Ok(other) => return Err(format!("unexpected wake result: {other:?}").into()),
        Err(error) => {
            drops.push(format!("wake: {error}"));
            old_reader = OldMacReader::new(
                fixture
                    .connect_machine_with_headers(&old_mac.bearer, &[])
                    .await?,
            )?;
        }
    }

    match old_reader
        .call_central::<ScheduleCommandRpc>(
            org.clone(),
            schedule_create_call(&sender, &target.address, due, 0xf250)?,
            0xf251,
        )
        .await
    {
        Ok(TypedCallResult::Answered { reply }) => {
            let envelope = ScheduleCommandRpc::take_reply(reply).ok_or("schedule reply variant")?;
            if !matches!(
                envelope.body.result,
                ScheduleResult::Failed(error) if error.code == ScheduleErrorCode::InvalidField
            ) {
                return Err("old Mac expected InvalidField for schedule".into());
            }
        }
        Ok(other) => return Err(format!("unexpected schedule result: {other:?}").into()),
        Err(error) => drops.push(format!("schedule: {error}")),
    }

    if !drops.is_empty() {
        return Err(format!(
            "old 0.1.256 Mac link dropped on {} probe(s):\n{}",
            drops.len(),
            drops.join("\n")
        )
        .into());
    }
    if old_reader.is_dropped() {
        return Err("old Mac socket dropped during closed-session probes".into());
    }
    Ok(())
}
