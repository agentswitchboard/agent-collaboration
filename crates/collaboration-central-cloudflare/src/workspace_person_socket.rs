//! Workerd socket wiring and strictly decoded private person attachments.

use super::{
    CentralObject, OrgRuntime,
    workspace_link_text::write_central_text,
    workspace_pending_mac_calls::PendingMacCalls,
    workspace_socket_attachment::{SOCKET_TAG_PREFIX, socket_open, socket_tag},
};
use central_link_protocol::{
    CentralCall, DataFrame, FrameDirection, LinkFrame, PersonLinkCloseCode, decode_text,
    encode_central_egress,
};
use collaboration_central_core::{
    PersonClientType, PersonConnectionState, PersonLinkAdmission, PersonLinkReply, PersonRevision,
    PersonSocketAttachment, PersonSocketRegistration,
    central_link_gate::{CentralLinkRoute, LINK_SUBPROTOCOL},
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Clock, IdSource};
use futures_util::future::{Either, select};
use std::pin::pin;
use worker::{
    Request, Response, Result, State, WebSocket, WebSocketIncomingMessage, WebSocketPair,
};

const PERSON_SOCKET_TAG: &str = "person-link";

pub(super) fn is_person_socket(state: &State, socket: &WebSocket) -> Result<bool> {
    Ok(state
        .as_raw()
        .get_tags(socket.as_ref())?
        .iter()
        .any(|tag| tag == PERSON_SOCKET_TAG))
}

impl CentralObject {
    /// Re-runs the front door's checks, then admits the bearer for `client`.
    pub(super) async fn upgrade_person_socket(
        &self,
        organization: OrganizationId,
        client: PersonClientType,
        request: &Request,
    ) -> Result<Response> {
        let route = match client {
            PersonClientType::Web => CentralLinkRoute::Web,
            PersonClientType::Cli => CentralLinkRoute::Cli,
        };
        let allowed_web_origin = crate::workspace_link_entry::allowed_web_origin(&self.env);
        let token = match crate::workspace_link_entry::gate(route, request, &allowed_web_origin)? {
            Ok(token) => token,
            Err(status) => return crate::workspace_link_entry::empty(status),
        };
        let runtime = self.runtime(organization).await?;
        let attachment = match runtime.admit_person_link(client, &token).await {
            Ok(PersonLinkAdmission::Admitted(attachment)) => attachment,
            Ok(PersonLinkAdmission::Refused) => {
                return Response::empty().map(|response| response.with_status(401));
            }
            Err(_) => return Response::empty().map(|response| response.with_status(503)),
        };
        let pair = WebSocketPair::new()?;
        pair.server.serialize_attachment(&PersonSocketRecord {
            person: attachment.clone(),
            ticket_feed_open: false,
        })?;
        let physical_tag = format!("{SOCKET_TAG_PREFIX}{}", self.link_ids.new_id());
        match runtime
            .register_person_socket(&attachment, || {
                self.state.accept_websocket_with_tags(
                    &pair.server,
                    &[PERSON_SOCKET_TAG, physical_tag.as_str()],
                );
            })
            .await
        {
            Ok(PersonSocketRegistration::Registered(())) => {
                // The 101 names only the constant subprotocol, never the bearer.
                let headers = worker::Headers::new();
                headers.set("sec-websocket-protocol", LINK_SUBPROTOCOL)?;
                Ok(Response::from_websocket(pair.client)?.with_headers(headers))
            }
            Ok(PersonSocketRegistration::Stale) => {
                Response::empty().map(|response| response.with_status(401))
            }
            Err(_) => Response::empty().map(|response| response.with_status(503)),
        }
    }

    pub(super) async fn handle_person_socket(
        &self,
        socket: WebSocket,
        incoming: WebSocketIncomingMessage,
    ) -> Result<()> {
        let Some(attachment) = read_attachment(&socket) else {
            return self.close_person_reconnect(&socket);
        };
        self.check_physical_organization(attachment.organization())?;
        #[cfg(feature = "test-support")]
        super::signin_launcher_controls::sample_clock(self, attachment.organization()).await?;
        let mut connection = PersonConnectionState::Admitted(attachment);
        let Some(attachment) = connection.check_time(self.clock.now().unix_millis()) else {
            return self.close_person_reconnect(&socket);
        };
        let runtime = self.runtime(attachment.organization().clone()).await?;
        let Some(text) = self.machine_text(&socket, incoming)? else {
            return Ok(());
        };
        let outcome = if is_person_create_session_call(&text) {
            let Some(tag) = socket_tag(&self.state, &socket) else {
                return self.close_person_reconnect(&socket);
            };
            let stopped = self.pending_mac_calls.socket_ended(tag);
            if !socket_open(&socket) {
                return Ok(());
            }
            match select(
                stopped,
                pin!(runtime.handle_person_link_text(attachment, &text)),
            )
            .await
            {
                Either::Left(_) => return Ok(()),
                Either::Right((outcome, _)) => outcome,
            }
        } else {
            runtime.handle_person_link_text(attachment, &text).await
        };
        let answered = self.answer_person_frame(&runtime, &socket, outcome).await;
        // A person's nudge commits a direct message for a session whose machine
        // socket this object may hold; offer it now, as after a machine frame
        // (`workspaces-boards-and-nudge/DEL-BN-1`).
        self.flush_ready_mail(&runtime).await;
        answered
    }

    async fn answer_person_frame(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
        outcome: std::result::Result<PersonLinkReply, central_storage::StoreFailure>,
    ) -> Result<()> {
        match outcome {
            Ok(PersonLinkReply::Frames(frames)) => {
                for frame in frames {
                    let text = encode_central_egress(&frame)
                        .map_err(|error| worker::Error::RustError(error.to_string()))?;
                    write_central_text(socket, text)?;
                }
                Ok(())
            }
            Ok(PersonLinkReply::Reconnect) => self.close_person_reconnect(socket),
            Ok(PersonLinkReply::OpenTicketAuthority { sync_id, scope }) => {
                self.ticket_feeds
                    .open(runtime, socket, || mark_ticket_feed(socket), sync_id, scope)
                    .await
            }
            Ok(PersonLinkReply::ProtocolViolation) => self.pending_mac_calls.close(
                &self.state,
                socket,
                1008,
                Some("unsupported person frame"),
            ),
            Err(_) => {
                self.pending_mac_calls
                    .close(&self.state, socket, 1011, Some("central unavailable"))
            }
        }
    }

    fn close_person_reconnect(&self, socket: &WebSocket) -> Result<()> {
        self.pending_mac_calls.close(
            &self.state,
            socket,
            PersonLinkCloseCode::Reconnect.code(),
            Some("reconnect"),
        )
    }
}

pub(super) fn close_affected(
    state: &State,
    pending_mac_calls: &PendingMacCalls,
    revision: &PersonRevision,
) {
    for socket in state.get_websockets_with_tag(PERSON_SOCKET_TAG) {
        let should_close = match read_attachment(&socket) {
            Some(attachment) => {
                PersonConnectionState::Admitted(attachment).observe_revision(revision)
            }
            None => true,
        };
        if should_close {
            let _ = pending_mac_calls.close(
                state,
                &socket,
                PersonLinkCloseCode::Reconnect.code(),
                Some("reconnect"),
            );
        }
    }
}

fn is_person_create_session_call(text: &str) -> bool {
    matches!(
        decode_text(text, FrameDirection::ToCentral),
        Ok(LinkFrame::Data(DataFrame::CallCentral { request, .. }))
            if matches!(request.as_ref(), CentralCall::CreateSession(_))
    )
}

/// What a person socket keeps across hibernation: its admitted facts, and whether a ticket
/// authority session was opened on it (see `workspace_ticket_feeds`).
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersonSocketRecord {
    person: PersonSocketAttachment,
    ticket_feed_open: bool,
}

fn read_record(socket: &WebSocket) -> Option<PersonSocketRecord> {
    socket
        .deserialize_attachment::<PersonSocketRecord>()
        .ok()
        .flatten()
        .filter(|record| record.person.is_well_formed())
}

fn read_attachment(socket: &WebSocket) -> Option<PersonSocketAttachment> {
    read_record(socket).map(|record| record.person)
}

fn mark_ticket_feed(socket: &WebSocket) -> Result<()> {
    let mut record = read_record(socket)
        .ok_or_else(|| worker::Error::RustError("person attachment missing".to_owned()))?;
    record.ticket_feed_open = true;
    socket.serialize_attachment(&record)
}

pub(super) fn person_ticket_feed_marked(socket: &WebSocket) -> bool {
    read_record(socket).is_some_and(|record| record.ticket_feed_open)
}
