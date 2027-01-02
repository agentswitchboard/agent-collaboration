//! Incoming link frames and the socket control writes they require.

use central_link_client::{
    AdmittedConnection, AttemptOutcome, ClientError, ClientEvent, ConnectionAttempt,
    WelcomeClockAnchor, link_frame_write_deadline,
};
use central_link_protocol::{
    CentralCallReply, CorrelationId, DataFrame, FrameDirection, LinkCallRefusal, LinkFrame,
    MacCapabilities, ProtocolError, TokenRenewalResult, TypedCallResult, decode_text,
    ticket_authority_feed::{SubscribeTicketAuthority, TicketAuthorityFeedFrame},
};
use futures_util::Sink;
use router_clock::ClockInstant;
use tokio_tungstenite::tungstenite::{Error as WebSocketError, Message};
use workspace_ids::MachineId;

use super::{
    BindingDriver, Control, Interrupted, bounded_wire_text, registration::RegistrationReplySettled,
};
use crate::{
    admitted_lane_policy::SocketReply,
    admitted_lane_socket::{AdmittedSocketLane, EventPermit},
    lane_writer::{FrameWrite, SendFence, write_fenced_frame},
    lease_source::LeaseSource,
    link_policy::{LinkInput, LinkStatus},
    mac_call_lane::MacCallArrival,
    wire_write_fence::{LinkConnector, WireWriteFence},
};

pub(super) enum SocketReceive {
    Continue,
    Close,
    RefuseCall {
        correlation_id: CorrelationId,
        reason: LinkCallRefusal,
    },
    CentralReply {
        attempt: ConnectionAttempt,
        correlation_id: CorrelationId,
        result: Box<TypedCallResult<CentralCallReply>>,
    },
}

impl<Binding, Source, MakeConnector, Connector> BindingDriver<'_, Binding, Source, MakeConnector>
where
    Binding: Clone + Eq + Send + Sync,
    Source: LeaseSource<Binding>,
    MakeConnector: Fn() -> Connector + Sync,
    Connector: LinkConnector,
{
    pub(super) fn receive_text(
        &mut self,
        attempt: &ConnectionAttempt,
        text: &str,
        started: ClockInstant,
        renewal_sent_at: Option<ClockInstant>,
        admitted_lane: &mut AdmittedSocketLane<'_>,
        permit: Option<EventPermit>,
    ) -> SocketReceive {
        match decode_text(text, FrameDirection::ToRouter) {
            Ok(frame) => self.receive_frame(
                attempt,
                frame,
                started,
                renewal_sent_at,
                admitted_lane,
                permit,
            ),
            Err(ProtocolError::UnknownTypedCall { correlation_id })
                if admitted_lane.is_registered(attempt) =>
            {
                match admitted_lane.admit_unknown_mac_call(correlation_id.clone()) {
                    MacCallArrival::Duplicate => SocketReceive::Continue,
                    MacCallArrival::Refuse(reason) => SocketReceive::RefuseCall {
                        correlation_id,
                        reason,
                    },
                    MacCallArrival::HandedOver | MacCallArrival::CloseConnection => {
                        tracing::warn!(reason = "unknown_call_intake", "Closing Central link");
                        SocketReceive::Close
                    }
                }
            }
            Err(_) => {
                tracing::warn!(reason = "frame_decode", "Closing Central link");
                SocketReceive::Close
            }
        }
    }

    pub(super) async fn complete_receive(
        &mut self,
        received: SocketReceive,
        socket: &mut (impl Sink<Message, Error = WebSocketError> + Unpin),
        control: &mut Control<'_, Binding>,
        admitted_lane: &mut AdmittedSocketLane<'_>,
        writes: &WireWriteFence,
    ) -> Result<bool, Interrupted> {
        match received {
            SocketReceive::Continue => Ok(true),
            SocketReceive::Close => Ok(false),
            SocketReceive::CentralReply {
                attempt,
                correlation_id,
                result,
            } => {
                if !admitted_lane.is_registered(&attempt)
                    || admitted_lane.registration_answered_as(&correlation_id)
                {
                    return match self.settle_registration_reply(
                        &attempt,
                        &correlation_id,
                        &result,
                        admitted_lane,
                    ) {
                        RegistrationReplySettled::KeepSocket => Ok(true),
                        RegistrationReplySettled::CloseSocket => Ok(false),
                        RegistrationReplySettled::Registered => {
                            self.announce_capabilities(socket, control, admitted_lane, writes)
                                .await
                        }
                    };
                }
                let now = self.clock.monotonic_now();
                if self
                    .state
                    .renewal_deadline()
                    .is_some_and(|deadline| now < deadline)
                {
                    admitted_lane
                        .calls
                        .answer(&attempt, &correlation_id, *result, now);
                }
                Ok(true)
            }
            SocketReceive::RefuseCall {
                correlation_id,
                reason,
            } => {
                let frame = DataFrame::MacCallReply {
                    correlation_id,
                    result: Box::new(TypedCallResult::Refused { reason }),
                };
                self.write_socket_control(frame, socket, control, admitted_lane, writes)
                    .await
            }
        }
    }

    /// Tells Central which Mac calls this socket handles, once its run is registered:
    /// the socket admits a Mac call only after registration, so Central learns it may
    /// call (and recover approval notices and endings) only when a call can be admitted.
    /// Every later frame on this socket is read after this write, so no Mac call can reach
    /// the socket while it is announced but unregistered.
    async fn announce_capabilities(
        &mut self,
        socket: &mut (impl Sink<Message, Error = WebSocketError> + Unpin),
        control: &mut Control<'_, Binding>,
        admitted_lane: &mut AdmittedSocketLane<'_>,
        writes: &WireWriteFence,
    ) -> Result<bool, Interrupted> {
        let frame = DataFrame::MacCapabilities(MacCapabilities {
            handled_calls: admitted_lane
                .handled_mac_calls()
                .for_central(self.client.central_vocabulary()),
        });
        let flushed = self
            .write_socket_control(frame, socket, control, admitted_lane, writes)
            .await?;
        // Only an announced socket is connected: one whose announcement failed is discarded
        // by the caller without ever publishing its registration.
        if flushed {
            self.publish_status();
        }
        if !flushed {
            return Ok(false);
        }
        self.subscribe_ticket_authority(socket, control, admitted_lane, writes)
            .await
    }

    /// Opens the ticket authority sync session for this connection when the Host receives the
    /// feed. The sink is fenced from the moment the session is named.
    async fn subscribe_ticket_authority(
        &mut self,
        socket: &mut (impl Sink<Message, Error = WebSocketError> + Unpin),
        control: &mut Control<'_, Binding>,
        admitted_lane: &mut AdmittedSocketLane<'_>,
        writes: &WireWriteFence,
    ) -> Result<bool, Interrupted> {
        let Some(sink) = admitted_lane.ticket_authority.clone() else {
            return Ok(true);
        };
        let Ok(sync_id) = self.client.mint_ticket_authority_sync() else {
            return Ok(false);
        };
        sink.begin(sync_id.clone());
        admitted_lane.ticket_sync = Some(sync_id.clone());
        let frame = DataFrame::SubscribeTicketAuthority(SubscribeTicketAuthority {
            sync_id,
            target_machine_id: self.machine_id.clone(),
        });
        self.write_socket_control(frame, socket, control, admitted_lane, writes)
            .await
    }

    async fn write_socket_control(
        &mut self,
        frame: DataFrame,
        socket: &mut (impl Sink<Message, Error = WebSocketError> + Unpin),
        control: &mut Control<'_, Binding>,
        admitted_lane: &mut AdmittedSocketLane<'_>,
        writes: &WireWriteFence,
    ) -> Result<bool, Interrupted> {
        let Some(authority_until) = self.state.renewal_deadline() else {
            return Ok(false);
        };
        let Ok(wire) = bounded_wire_text(&LinkFrame::Data(frame)) else {
            return Ok(false);
        };
        let fence = SendFence {
            send_before: authority_until,
            authority_until,
            write_until: link_frame_write_deadline(self.clock.monotonic_now()),
        };
        let write = control.during(write_fenced_frame(
            socket,
            wire,
            fence,
            self.clock.as_ref(),
            writes,
        ));
        let outcome = admitted_lane
            .keeping_reply_deadline(self.clock.as_ref(), write)
            .await?;
        Ok(matches!(outcome, FrameWrite::Flushed) && self.clock.monotonic_now() < authority_until)
    }

    pub(super) fn receive_frame(
        &mut self,
        attempt: &ConnectionAttempt,
        frame: LinkFrame,
        started: ClockInstant,
        renewal_sent_at: Option<ClockInstant>,
        admitted_lane: &mut AdmittedSocketLane<'_>,
        permit: Option<EventPermit>,
    ) -> SocketReceive {
        let reply = match frame {
            LinkFrame::Data(DataFrame::Reply {
                correlation_id,
                result,
            }) => SocketReply::Request {
                correlation_id,
                result,
            },
            LinkFrame::Data(DataFrame::RequestStatusReply {
                correlation_id,
                result,
            }) => SocketReply::RequestStatus {
                correlation_id,
                result,
            },
            LinkFrame::Data(DataFrame::ReceiptResults {
                correlation_id,
                results,
            }) => SocketReply::ReceiptResults {
                correlation_id,
                results,
            },
            other => {
                let event = match self.client.receive(attempt, other) {
                    Ok(event) => event,
                    Err(ClientError::WelcomeForAnotherMachine { actual, .. }) => {
                        tracing::warn!(reason = "welcome_mismatch", "Closing Central link");
                        return self.refuse_welcome_for_another_machine(attempt, actual);
                    }
                    Err(error) => {
                        tracing::warn!(%error,"Central link rejected incoming frame");
                        return SocketReceive::Close;
                    }
                };
                return self.receive_event(
                    attempt,
                    event,
                    started,
                    renewal_sent_at,
                    admitted_lane,
                    permit,
                );
            }
        };
        if !admitted_lane.is_admitted() {
            return SocketReceive::Close;
        }
        let now = self.clock.monotonic_now();
        if self
            .state
            .renewal_deadline()
            .is_some_and(|deadline| now < deadline)
        {
            if admitted_lane.is_registered(attempt) {
                admitted_lane.calls.record_link_healthy(attempt, now);
            }
            admitted_lane.reply(attempt, reply, now, self.clock.as_ref());
        }
        SocketReceive::Continue
    }

    /// Hand the policy the machine Central named. The policy faults without a
    /// retry time and the client parks on that fault, so neither redials with
    /// a credential whose every dial displaces the other machine's link.
    fn refuse_welcome_for_another_machine(
        &mut self,
        attempt: &ConnectionAttempt,
        machine_id: MachineId,
    ) -> SocketReceive {
        let now = self.clock.monotonic_now();
        // Central granted this Router no authority on this connection.
        let _ = self.apply(LinkInput::Welcome {
            attempt: attempt.clone(),
            machine_id,
            deadline: now,
            now,
        });
        if let LinkStatus::Fault { kind } = self.state.status() {
            let _ = self
                .client
                .finish_attempt(attempt, AttemptOutcome::Fault { kind });
        }
        SocketReceive::Close
    }

    fn receive_event(
        &mut self,
        attempt: &ConnectionAttempt,
        event: ClientEvent,
        started: ClockInstant,
        renewal_sent_at: Option<ClockInstant>,
        admitted_lane: &mut AdmittedSocketLane<'_>,
        permit: Option<EventPermit>,
    ) -> SocketReceive {
        match event {
            ClientEvent::Welcomed {
                central_time,
                effective_expires_at,
            } => {
                let lifetime = (effective_expires_at - central_time)
                    .to_std()
                    .unwrap_or_default();
                let now = self.clock.monotonic_now();
                let accepted = self
                    .apply(LinkInput::Welcome {
                        attempt: attempt.clone(),
                        // The client returns Welcomed only when Central named this machine.
                        machine_id: self.machine_id.clone(),
                        deadline: started.after(lifetime),
                        now,
                    })
                    .is_some();
                if !accepted {
                    return SocketReceive::Close;
                }
                if self.state.renewal_deadline().is_none() {
                    return SocketReceive::Continue;
                }
                // Admit the socket now; its Mac capabilities wait for its registered run.
                let admitted = admitted_lane.admit(AdmittedConnection {
                    connection: attempt.clone(),
                    clock_anchor: WelcomeClockAnchor {
                        central_time,
                        observed_at: now,
                    },
                });
                if admitted {
                    SocketReceive::Continue
                } else {
                    SocketReceive::Close
                }
            }
            ClientEvent::TokenRenewal {
                correlation_id,
                result,
            } => {
                let event = match result {
                    TokenRenewalResult::Renewed {
                        central_time,
                        effective_expires_at,
                    } => {
                        let Some(sent_at) = renewal_sent_at else {
                            return SocketReceive::Continue;
                        };
                        let lifetime = (effective_expires_at - central_time)
                            .to_std()
                            .unwrap_or_default();
                        LinkInput::RenewalAccepted {
                            attempt: attempt.clone(),
                            correlation_id,
                            deadline: sent_at.after(lifetime),
                            now: self.clock.monotonic_now(),
                        }
                    }
                    TokenRenewalResult::Refused { reason } => {
                        tracing::warn!(?reason, "Central link renewal refused");
                        LinkInput::RenewalRefused {
                            attempt: attempt.clone(),
                            correlation_id,
                            reason,
                            now: self.clock.monotonic_now(),
                        }
                    }
                };
                let _ = self.apply(event);
                SocketReceive::Continue
            }
            event @ ClientEvent::Deliver { .. } => {
                if admitted_lane.deliver(event, permit, self.clock.as_ref()) {
                    SocketReceive::Continue
                } else {
                    SocketReceive::Close
                }
            }
            ClientEvent::Pong => {
                let now = self.clock.monotonic_now();
                if admitted_lane.is_registered(attempt)
                    && self
                        .state
                        .renewal_deadline()
                        .is_some_and(|deadline| now < deadline)
                {
                    admitted_lane.calls.record_link_healthy(attempt, now);
                }
                SocketReceive::Continue
            }
            ClientEvent::CentralCallReply {
                correlation_id,
                result,
            } if admitted_lane.is_admitted() => SocketReceive::CentralReply {
                attempt: attempt.clone(),
                correlation_id,
                result,
            },
            ClientEvent::CallMac {
                correlation_id,
                request,
            } => {
                let Some(registered) = admitted_lane.registered_connection(attempt) else {
                    return SocketReceive::Close;
                };
                match admitted_lane.admit_mac_call(
                    correlation_id.clone(),
                    registered,
                    request,
                    &self.machine_id,
                ) {
                    MacCallArrival::Duplicate | MacCallArrival::HandedOver => {
                        SocketReceive::Continue
                    }
                    MacCallArrival::Refuse(reason) => SocketReceive::RefuseCall {
                        correlation_id,
                        reason,
                    },
                    MacCallArrival::CloseConnection => {
                        tracing::warn!(reason = "mac_call_intake", "Closing Central link");
                        SocketReceive::Close
                    }
                }
            }
            ClientEvent::CentralCallReply { .. }
            | ClientEvent::ReceiptResults { .. }
            | ClientEvent::LateReply { .. }
            | ClientEvent::Reply { .. } => SocketReceive::Close,
            ClientEvent::TicketAuthority(frame) => receive_ticket_authority(admitted_lane, *frame),
        }
    }
}

/// Hands one feed frame of this socket's session to the Host. Central's refusal of the session
/// is an answer: the Host fences reads and the connection keeps carrying every other call. A
/// frame for no session, for another session, or one the Host cannot apply replaces the
/// connection.
fn receive_ticket_authority(
    admitted_lane: &AdmittedSocketLane<'_>,
    frame: TicketAuthorityFeedFrame,
) -> SocketReceive {
    let (Some(sink), Some(sync_id)) = (&admitted_lane.ticket_authority, &admitted_lane.ticket_sync)
    else {
        return SocketReceive::Close;
    };
    if frame.sync_id() != sync_id {
        return SocketReceive::Close;
    }
    let refused_by_central = matches!(frame, TicketAuthorityFeedFrame::Refused(_));
    if sink.receive(frame) || refused_by_central {
        SocketReceive::Continue
    } else {
        SocketReceive::Close
    }
}
