//! The open socket's serving loop: one admitted socket's reads, writes, timers and lease
//! renewal until it closes or the driver is interrupted.

use central_link_client::{ClientAction, ConnectionAttempt, LinkLocalFault};
use central_link_protocol::{DataFrame, LinkFrame, MachineLinkCloseCode};
use futures_util::{Sink, Stream};
use tokio_tungstenite::tungstenite::{Error as WebSocketError, Message};

use super::{
    BindingDriver, Control, Interrupted, SocketAttemptTiming, delivery_stall_deadline,
    mac_calls::{ReplyWindow, ReplyWrite},
    sleep_if_due,
};
use crate::{
    admitted_lane_socket::AdmittedSocketLane,
    lease_source::{LeaseFailure, LeaseFuture, LeaseSource},
    link_lane::LinkLaneOwner,
    link_policy::{LinkEffect, LinkInput},
    socket_input::{SocketInput, SocketPriority, next_socket_input},
    wire_write_fence::LinkConnector,
};

impl<Binding, Source, MakeConnector, Connector> BindingDriver<'_, Binding, Source, MakeConnector>
where
    Binding: Clone + Eq + Send + Sync,
    Source: LeaseSource<Binding>,
    MakeConnector: Fn() -> Connector + Sync,
    Connector: LinkConnector,
{
    #[expect(
        clippy::too_many_arguments,
        reason = "Reuse this socket's custody lane and exact driver attempt."
    )]
    pub(super) async fn serve_socket(
        &mut self,
        socket: &mut (
                 impl Stream<Item = Result<Message, WebSocketError>>
                 + Sink<Message, Error = WebSocketError>
                 + Unpin
             ),
        attempt: &ConnectionAttempt,
        binding: &Binding,
        timing: SocketAttemptTiming<'_>,
        control: &mut Control<'_, Binding>,
        lane_owner: &mut LinkLaneOwner,
        admitted_lane: &mut AdmittedSocketLane<'_>,
    ) -> Result<(), Interrupted> {
        let mut acquiring: Option<LeaseFuture<'_, Binding>> = None;
        let mut renewal_sent_at = None;
        let mut priority = SocketPriority::ReadFrame;
        let mut read_paused_at = None;
        let mut delivery_stall_at = None;
        let clock = self.clock.clone();
        loop {
            let now = self.clock.monotonic_now();
            admitted_lane.expire(now);
            self.registration.expire(now);
            let effects = self.apply(LinkInput::Tick { now }).unwrap_or_default();
            self.publish_status();
            for effect in effects {
                match effect {
                    LinkEffect::NeedLease { newer_than, .. } => {
                        acquiring = Some(self.lease_source.acquire(binding, newer_than));
                    }
                    LinkEffect::BackOff { .. } => {
                        let _ = self.client.closed(attempt);
                        return Ok(());
                    }
                    LinkEffect::RenewOnSocket { .. } | LinkEffect::EndEnrollment { .. } => {}
                }
            }
            if self.state.ending().is_some() {
                return Ok(());
            }
            if self.state.dial_requirement().is_some() {
                let _ = self.client.closed(attempt);
                return Ok(());
            }
            if admitted_lane.mac_calls.try_poll_dropped() {
                tracing::warn!(reason = "answer_dropped", "Closing Central link");
                self.close(attempt, None);
                return Ok(());
            }
            let can_read = admitted_lane.can_read_without_delay();
            if can_read || !admitted_lane.is_admitted() {
                delivery_stall_at = None;
            } else if let Some(authority_until) = self.state.renewal_deadline() {
                let deadline = delivery_stall_at
                    .get_or_insert_with(|| delivery_stall_deadline(now, authority_until));
                if now >= *deadline {
                    admitted_lane.mark_local_fault(LinkLocalFault::DeliveryConsumerStalled);
                    self.close(attempt, None);
                    return Ok(());
                }
            }
            if !self.registration.has_welcome()
                && let Some(admission) = admitted_lane.admitted_connection()
            {
                if !self.registration.welcomed(admission.clone()) {
                    self.close(attempt, None);
                    return Ok(());
                }
                self.publish_status();
            }
            if self.registration.write_due(now) {
                if !self
                    .write_registration(
                        socket,
                        attempt,
                        binding,
                        control,
                        admitted_lane,
                        timing.writes,
                        delivery_stall_at,
                    )
                    .await?
                {
                    return Ok(());
                }
                self.publish_status();
                continue;
            }
            let client_action = if can_read {
                if let Some(paused_at) = read_paused_at.take() {
                    self.client
                        .defer_heartbeat(attempt, now.saturating_duration_since(paused_at));
                }
                self.client.poll_time()
            } else {
                read_paused_at.get_or_insert(now);
                None
            };
            match client_action {
                Some(ClientAction::SendPing) => {
                    if !admitted_lane
                        .keeping_reply_deadline(
                            clock.as_ref(),
                            self.write_heartbeat(socket, attempt, control),
                        )
                        .await?
                    {
                        return Ok(());
                    }
                    continue;
                }
                Some(ClientAction::Reconnect { .. }) => {
                    let reason = if self.state.renewal_deadline().is_some() {
                        "heartbeat_timeout"
                    } else {
                        "welcome_timeout"
                    };
                    tracing::warn!(reason, "Central link response deadline elapsed");
                    self.close(attempt, None);
                    return Ok(());
                }
                Some(ClientAction::CallsExpired { .. }) => continue,
                Some(ClientAction::Connect { .. }) => {
                    self.close(attempt, None);
                    return Ok(());
                }
                None => {}
            }
            let deadline = can_read
                .then(|| self.client.next_deadline())
                .flatten()
                .into_iter()
                .chain(self.state.next_deadline())
                .chain(admitted_lane.reply_deadline())
                .chain(self.registration.next_deadline())
                .chain(delivery_stall_at)
                .min();
            let can_write_work = acquiring.is_none()
                && admitted_lane.is_registered(attempt)
                && self.work_write_can_start(self.clock.monotonic_now());
            let can_offer = admitted_lane.can_offer();
            let read_admission = admitted_lane.read_admission();
            #[cfg(feature = "driver-waits")]
            crate::driver_wait::publish_driver_wait(self.serving_wait(
                attempt,
                acquiring.is_some(),
                can_write_work,
                admitted_lane,
            ));
            let calls = can_write_work.then_some((&admitted_lane.calls, attempt));
            let mac_calls = &mut admitted_lane.mac_calls;
            let input = control
                .during(async {
                    tokio::select! {
                        biased;
                        () = admitted_lane.calls.retirement_requested(attempt) => SocketInput::Retire,
                        () = sleep_if_due(self.clock.as_ref(), deadline) => SocketInput::Timer,
                        input = next_socket_input(
                            socket,
                            &mut acquiring,
                            &mut lane_owner.commands,
                            can_offer,
                            read_admission,
                            priority,
                            calls,
                            mac_calls,
                            can_write_work,
                        ) => input,
                    }
                })
                .await;
            #[cfg(feature = "driver-waits")]
            crate::driver_wait::publish_driver_wait(crate::driver_wait::DriverWait::Busy);
            let input = input?;
            // Rotate first poll across the effect lanes. A Close already
            // read below ends the attempt before another lane can run.
            priority = match &input {
                SocketInput::Retire
                | SocketInput::Timer
                | SocketInput::EventSpace
                | SocketInput::MacCallDropped => priority,
                SocketInput::Frame(..) => SocketPriority::AcquireLease,
                SocketInput::Lease(_) => SocketPriority::AcceptCommand,
                SocketInput::Command(_) => SocketPriority::AcceptCall,
                SocketInput::Call => SocketPriority::WriteMacCallReply,
                SocketInput::MacCallReply => SocketPriority::ReadFrame,
            };
            match input {
                SocketInput::Retire => {
                    self.close(attempt, None);
                    return Ok(());
                }
                SocketInput::Timer => {}
                SocketInput::EventSpace => {
                    let authority_live = self
                        .state
                        .renewal_deadline()
                        .is_some_and(|deadline| self.clock.monotonic_now() < deadline);
                    if authority_live && !admitted_lane.publish_admission() {
                        self.close(attempt, None);
                        return Ok(());
                    }
                }
                SocketInput::Frame(Some(Ok(Message::Close(frame))), _) => {
                    let code = frame
                        .and_then(|frame| MachineLinkCloseCode::from_code(u16::from(frame.code)));
                    log::trace!("Central link received a close classified as {code:?}");
                    tracing::warn!(?code, "Central link peer closed");
                    admitted_lane.observed_carrier_close(code);
                    self.close(attempt, code);
                    return Ok(());
                }
                SocketInput::Frame(Some(Ok(Message::Text(text))), permit) => {
                    let received = self.receive_text(
                        attempt,
                        text.as_str(),
                        timing.started,
                        renewal_sent_at,
                        admitted_lane,
                        permit,
                    );
                    if let Some(renewed) = self.state.take_accepted_renewal() {
                        // The same physical registration can only be republished
                        // here, after the policy accepted its pending renewal.
                        lane_owner.registered.send_if_modified(|registered| {
                            registered
                                .as_ref()
                                .is_some_and(|live| live.admitted().connection == renewed)
                        });
                    }
                    if !self
                        .complete_receive(received, socket, control, admitted_lane, timing.writes)
                        .await?
                    {
                        self.close(attempt, None);
                        return Ok(());
                    }
                }
                SocketInput::Frame(Some(Ok(Message::Ping(_) | Message::Pong(_))), _) => {}
                SocketInput::Frame(frame, _) => {
                    let reason = match frame {
                        None => "eof",
                        Some(Err(_)) => "transport_error",
                        Some(Ok(_)) => "unexpected_frame",
                    };
                    tracing::warn!(reason, "Central link receive failed");
                    self.close(attempt, None);
                    return Ok(());
                }
                SocketInput::Command(request) => {
                    if !self
                        .write_command(
                            socket,
                            attempt,
                            request,
                            control,
                            admitted_lane,
                            timing.writes,
                            delivery_stall_at,
                        )
                        .await?
                    {
                        return Ok(());
                    }
                }
                SocketInput::Call => {
                    if !self
                        .write_work_call(
                            socket,
                            attempt,
                            control,
                            admitted_lane,
                            timing.writes,
                            delivery_stall_at,
                        )
                        .await?
                    {
                        self.close(attempt, None);
                        return Ok(());
                    }
                }
                SocketInput::MacCallReply => {
                    if self
                        .write_mac_call_reply(
                            socket,
                            control,
                            admitted_lane,
                            timing.writes,
                            delivery_stall_at,
                            ReplyWindow::Serving,
                        )
                        .await?
                        == ReplyWrite::Close
                    {
                        self.close(attempt, None);
                        return Ok(());
                    }
                }
                SocketInput::MacCallDropped => {
                    tracing::warn!(reason = "answer_dropped", "Closing Central link");
                    self.close(attempt, None);
                    return Ok(());
                }
                SocketInput::Lease(result) => {
                    acquiring = None;
                    match result {
                        Ok(lease) => {
                            let now = self.clock.monotonic_now();
                            let correlation_id = self
                                .client
                                .renewal_correlation(attempt)
                                .map_err(|_| Interrupted::Stopped)?;
                            let sent = self
                                .apply(LinkInput::RenewalLease {
                                    attempt: attempt.clone(),
                                    lease: lease.window,
                                    correlation_id: correlation_id.clone(),
                                    now,
                                })
                                .is_some();
                            if sent {
                                renewal_sent_at = Some(now);
                                let frame = LinkFrame::Data(DataFrame::RenewMachineToken {
                                    correlation_id,
                                    token: lease.token,
                                });
                                let stalled = admitted_lane
                                    .wait_for_delivery_stall(clock.as_ref(), delivery_stall_at);
                                let renewal = admitted_lane.keeping_reply_deadline(
                                    clock.as_ref(),
                                    self.write(socket, frame, control),
                                );
                                let result = tokio::select! {
                                    biased;
                                    () = stalled => None,
                                    result = renewal => Some(result?),
                                };
                                if result.is_none() {
                                    admitted_lane
                                        .mark_local_fault(LinkLocalFault::DeliveryConsumerStalled);
                                }
                                if !matches!(result, Some(Ok(()))) {
                                    tracing::warn!(
                                        reason = "renewal_write",
                                        "Closing Central link"
                                    );
                                    self.close(attempt, None);
                                    return Ok(());
                                }
                            } else {
                                let _ = self.apply(LinkInput::RenewalUnavailable {
                                    attempt: attempt.clone(),
                                });
                            }
                        }
                        Err(LeaseFailure::EnrollmentEnded) => {
                            tracing::warn!(
                                reason = "enrollment_ended",
                                "Central link renewal lease failed"
                            );
                            let _ = self.apply(LinkInput::LeaseEnded {
                                binding: binding.clone(),
                            });
                            return Ok(());
                        }
                        Err(reason @ (LeaseFailure::Fault | LeaseFailure::Unavailable { .. })) => {
                            tracing::warn!(?reason, "Central link renewal lease failed");
                            let _ = self.apply(LinkInput::RenewalUnavailable {
                                attempt: attempt.clone(),
                            });
                        }
                    }
                }
            }
        }
    }

    /// What the serving driver waits for as it parks on its socket: its registration's retry
    /// while no heartbeat waits for its pong; idle when nothing of its own is in flight;
    /// otherwise busy. A renewal is scheduled (nothing in flight) exactly when the next link
    /// deadline is that schedule, before the authority's own deadline. Typed Central calls
    /// are their own queue: one on the wire keeps the driver busy; a merely queued one does
    /// only while work may be written, since inside the renewal fence it waits on time.
    #[cfg(feature = "driver-waits")]
    fn serving_wait(
        &self,
        attempt: &ConnectionAttempt,
        acquiring_lease: bool,
        can_write_work: bool,
        admitted_lane: &AdmittedSocketLane<'_>,
    ) -> crate::driver_wait::DriverWait {
        use crate::{
            central_call_policy::CallPhase, driver_wait::DriverWait, link_policy::LinkStatus,
        };
        if let Some(until) = self.registration.pending_retry_at() {
            return if self.client.heartbeat_unanswered() {
                DriverWait::Busy
            } else {
                DriverWait::RegistrationRetry { until }
            };
        }
        let registered = matches!(
            self.registration
                .status(self.state.status(), &self.machine_id),
            LinkStatus::Connected { .. }
        );
        let renewal_scheduled = matches!(
            (self.state.next_deadline(), self.state.renewal_deadline()),
            (Some(next), Some(authority)) if next < authority
        );
        let typed_call_pending = match admitted_lane.calls.unsettled_call_phase(attempt) {
            None => false,
            Some(CallPhase::InLine | CallPhase::Queued) => can_write_work,
            Some(CallPhase::Writing | CallPhase::Written | CallPhase::Settled) => true,
        };
        let idle = registered
            && renewal_scheduled
            && !acquiring_lease
            && !self.client.heartbeat_unanswered()
            && !self.client.calls_unanswered()
            && !typed_call_pending
            && admitted_lane.reply_deadline().is_none()
            && admitted_lane.mac_calls.open_call_count() == 0
            && !admitted_lane.mac_calls.has_ready_answer();
        if idle {
            DriverWait::Idle
        } else {
            DriverWait::Busy
        }
    }
}
