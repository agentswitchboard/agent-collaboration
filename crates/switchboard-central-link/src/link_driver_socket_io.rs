//! Socket command writes, heartbeat/control framing, and bounded wire helpers.

use std::{future::pending, time::Duration};

use central_link_client::{ConnectionAttempt, LinkLocalFault, link_frame_write_deadline};
use central_link_protocol::{DataFrame, FrameDirection, LinkFrame, encode_text};
use futures_util::{FutureExt, Sink, SinkExt};
use router_clock::{ClockInstant, RuntimeClock};
use tokio_tungstenite::tungstenite::{Error as WebSocketError, Message};

use super::{BindingDriver, Control, Interrupted, SocketWriteFailure};
use crate::{
    admitted_lane_socket::{AdmittedSocketLane, FrameOffer},
    lane_writer::{FrameWrite, SendFence, write_fenced_frame},
    lease_source::LeaseSource,
    link_lane::LaneRequest,
    socket_upgrade::{MAX_CREDENTIAL_BYTES, MAX_OUTBOUND_TEXT_BYTES},
    wire_write_fence::{LinkConnector, WireWriteFence},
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
        reason = "Use the exact socket, attempt, control, lane, and write fence owned by serve_socket."
    )]
    pub(super) async fn write_command(
        &mut self,
        socket: &mut (impl Sink<Message, Error = WebSocketError> + Unpin),
        attempt: &ConnectionAttempt,
        request: LaneRequest,
        control: &mut Control<'_, Binding>,
        admitted_lane: &mut AdmittedSocketLane<'_>,
        writes: &WireWriteFence,
        delivery_stall_at: Option<ClockInstant>,
    ) -> Result<bool, Interrupted> {
        match admitted_lane.offer(request, self.clock.monotonic_now()) {
            FrameOffer::Declined => Ok(true),
            FrameOffer::Reconnect => {
                self.close(attempt, None);
                Ok(false)
            }
            FrameOffer::Queued {
                wire,
                send_before,
                settle_before,
            } => {
                let Some(authority_until) = self.state.renewal_deadline() else {
                    self.close(attempt, None);
                    return Ok(false);
                };
                let clock = self.clock.clone();
                let write_began_at = clock.monotonic_now();
                let base_write_until = link_frame_write_deadline(write_began_at);
                let write_until =
                    settle_before.map_or(base_write_until, |cap| base_write_until.min(cap));
                let fence = SendFence {
                    send_before,
                    authority_until,
                    write_until,
                };
                let stalled =
                    admitted_lane.wait_for_delivery_stall(clock.as_ref(), delivery_stall_at);
                let writing = control.during(write_fenced_frame(
                    socket,
                    wire,
                    fence,
                    clock.as_ref(),
                    writes,
                ));
                let outcome = tokio::select! {
                    biased;
                    () = stalled => None,
                    outcome = writing => Some(outcome),
                };
                let Some(outcome) = outcome else {
                    if writes.crossed() {
                        admitted_lane.start_write();
                    }
                    admitted_lane.mark_local_fault(LinkLocalFault::DeliveryConsumerStalled);
                    self.close(attempt, None);
                    return Ok(false);
                };
                match outcome {
                    Err(reason) => {
                        if writes.crossed() {
                            admitted_lane.start_write();
                        }
                        Err(reason)
                    }
                    Ok(FrameWrite::Flushed) => {
                        admitted_lane.start_write();
                        admitted_lane.finish_write(write_began_at, self.clock.monotonic_now());
                        Ok(true)
                    }
                    Ok(FrameWrite::Untouched(cause)) => {
                        admitted_lane.reject_write(cause);
                        Ok(true)
                    }
                    Ok(FrameWrite::DiscardUntouched(cause)) => {
                        admitted_lane.reject_write(cause);
                        self.close(attempt, None);
                        Ok(false)
                    }
                    Ok(FrameWrite::PossiblyWritten) => {
                        admitted_lane.start_write();
                        self.close(attempt, None);
                        Ok(false)
                    }
                }
            }
        }
    }

    pub(super) async fn write_heartbeat(
        &mut self,
        socket: &mut (impl Sink<Message> + Unpin),
        attempt: &ConnectionAttempt,
        control: &mut Control<'_, Binding>,
    ) -> Result<bool, Interrupted> {
        if self.write(socket, LinkFrame::Ping, control).await?.is_ok()
            && self
                .client
                .ping_written(attempt, self.clock.monotonic_now())
                .is_ok()
        {
            return Ok(true);
        }
        self.close(attempt, None);
        Ok(false)
    }

    pub(super) async fn write(
        &mut self,
        socket: &mut (impl Sink<Message> + Unpin),
        frame: LinkFrame,
        control: &mut Control<'_, Binding>,
    ) -> Result<Result<(), SocketWriteFailure>, Interrupted> {
        let wire = match bounded_wire_text(&frame) {
            Ok(wire) => wire,
            Err(reason) => return Ok(Err(reason)),
        };
        let deadline = self.write_deadline();
        control
            .during(async {
                tokio::select! {
                    biased;
                    () = self.clock.sleep_until(deadline) => Err(SocketWriteFailure::DeadlineReached),
                    result = socket.send(Message::Text(wire.into())) => result.map_err(|_| SocketWriteFailure::Transport),
                }
            })
            .await
    }

    fn write_deadline(&self) -> ClockInstant {
        let limit = link_frame_write_deadline(self.clock.monotonic_now());
        self.state
            .renewal_deadline()
            .map_or(limit, |deadline| deadline.min(limit))
    }
}

pub(crate) fn finish_socket(socket: &mut (impl Sink<Message> + Unpin), writes: &WireWriteFence) {
    // A discarded frame may still live in Tungstenite or TLS. Dropping the
    // transport is the only teardown that cannot flush that output.
    if !writes.must_discard() {
        let _ = socket.send(Message::Close(None)).now_or_never();
    }
}

pub(super) fn delivery_stall_deadline(
    now: ClockInstant,
    authority_until: ClockInstant,
) -> ClockInstant {
    // A local durable intake has up to five seconds to catch up, and the
    // connection retains three quarters of its remaining authority for renewal.
    let remaining = authority_until.saturating_duration_since(now);
    now.after(Duration::from_secs(5).min(remaining / 4))
}

pub(super) fn bounded_wire_text(frame: &LinkFrame) -> Result<String, SocketWriteFailure> {
    if let LinkFrame::Data(DataFrame::RenewMachineToken { token, .. }) = frame
        && token.expose().len() > MAX_CREDENTIAL_BYTES
    {
        return Err(SocketWriteFailure::SizeLimit);
    }
    let wire = encode_text(frame, FrameDirection::ToCentral)
        .map_err(|_| SocketWriteFailure::InvalidFrame)?;
    if wire.len() > MAX_OUTBOUND_TEXT_BYTES {
        return Err(SocketWriteFailure::SizeLimit);
    }
    Ok(wire)
}

pub(super) async fn sleep_if_due(clock: &dyn RuntimeClock, deadline: Option<ClockInstant>) {
    match deadline {
        Some(deadline) => clock.sleep_until(deadline).await,
        None => pending().await,
    }
}
