//! Writes one Central-to-Mac reply through the same bounded writer as work calls, and on
//! shutdown flushes the answers handlers had already given before the socket closes.

use central_link_client::{LinkLocalFault, MacCallResponse, link_frame_write_deadline};
use central_link_protocol::{DataFrame, LinkFrame, TypedCallResult};
use futures_util::Sink;
use router_clock::ClockInstant;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::{Error as WebSocketError, Message};

use super::{BindingDriver, Control, Interrupted, bounded_wire_text};
use crate::{
    admitted_lane_socket::AdmittedSocketLane,
    lane_writer::{FrameWrite, SendFence, write_fenced_frame},
    lease_source::LeaseSource,
    wire_write_fence::{LinkConnector, WireWriteFence},
};

impl<Binding, Source, MakeConnector, Connector> BindingDriver<'_, Binding, Source, MakeConnector>
where
    Binding: Clone + Eq + Send + Sync,
    Source: LeaseSource<Binding>,
    MakeConnector: Fn() -> Connector + Sync,
    Connector: LinkConnector,
{
    pub(super) async fn write_mac_call_reply(
        &mut self,
        socket: &mut (impl Sink<Message, Error = WebSocketError> + Unpin),
        control: &mut Control<'_, Binding>,
        lane: &mut AdmittedSocketLane<'_>,
        writes: &WireWriteFence,
        delivery_stall_at: Option<ClockInstant>,
    ) -> Result<bool, Interrupted> {
        let clock = self.clock.clone();
        let now = clock.monotonic_now();
        let Some(authority_until) = self.state.renewal_deadline() else {
            return Ok(false);
        };
        let renewal_fence = self.state.next_deadline().unwrap_or(authority_until);
        if !self.work_write_can_start(now) {
            return Ok(true);
        }
        let Some((correlation_id, response)) = lane.mac_calls.begin_write() else {
            return Ok(true);
        };
        // Kept so an interrupted write that staged nothing can hand the answer back.
        let unwritten = response.clone();
        let result = match response {
            MacCallResponse::Answered(reply) => TypedCallResult::Answered { reply: *reply },
            MacCallResponse::Refused(reason) => TypedCallResult::Refused { reason },
        };
        let frame = LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id: correlation_id.clone(),
            result: Box::new(result),
        });
        let Ok(wire) = bounded_wire_text(&frame) else {
            lane.mac_calls.write_not_flushed(&correlation_id);
            log::debug!("closing Central link after Mac call reply exceeded frame limits");
            return Ok(false);
        };
        let write_until = link_frame_write_deadline(now);
        let fence = SendFence {
            send_before: write_until.min(authority_until).min(renewal_fence),
            authority_until: authority_until.min(renewal_fence),
            write_until,
        };
        let stalled = lane.wait_for_delivery_stall(clock.as_ref(), delivery_stall_at);
        let writing = lane.keeping_reply_deadline(
            clock.as_ref(),
            control.during(write_fenced_frame(
                socket,
                wire,
                fence,
                clock.as_ref(),
                writes,
            )),
        );
        let result = tokio::select! {
            biased;
            () = stalled => None,
            result = writing => Some(result),
        };
        match result {
            None => {
                lane.mac_calls.write_not_flushed(&correlation_id);
                lane.mark_local_fault(LinkLocalFault::DeliveryConsumerStalled);
                Ok(false)
            }
            // Interrupted before the transport took a byte (no frame staged, nothing to
            // discard): the answer is still whole, and waits for the next write.
            Some(Err(interrupted)) if !writes.must_discard() => {
                lane.mac_calls.write_untouched(correlation_id, unwritten);
                Err(interrupted)
            }
            Some(Err(interrupted)) => {
                lane.mac_calls.write_not_flushed(&correlation_id);
                Err(interrupted)
            }
            Some(Ok(FrameWrite::Flushed)) => {
                lane.mac_calls.write_flushed(&correlation_id);
                Ok(true)
            }
            Some(Ok(_)) => {
                lane.mac_calls.write_not_flushed(&correlation_id);
                log::debug!("closing Central link after Mac call reply was not flushed");
                Ok(false)
            }
        }
    }

    /// On shutdown, writes every Central-to-Mac answer a handler had already given before the
    /// socket closes. A handler that settles its calls ahead of the link's stop (the notice
    /// lane's gate, `approvals/R51`) so reaches the live link, and so does an answer whose
    /// write the stop interrupted before its first byte. Shutdown does not interrupt these
    /// writes; each stays bounded by the writer's own fence, and a frame that may be half
    /// written, a refused or unflushed write, or a changed setting ends the flush. Nothing waits
    /// for a call that has no answer yet.
    pub(super) async fn flush_answered_mac_calls(
        &mut self,
        socket: &mut (impl Sink<Message, Error = WebSocketError> + Unpin),
        control: &Control<'_, Binding>,
        lane: &mut AdmittedSocketLane<'_>,
        writes: &WireWriteFence,
    ) {
        if writes.must_discard() {
            return;
        }
        let _ = lane.mac_calls.try_poll_dropped();
        // A stop that never comes: these writes outlive the driver's own shutdown signal.
        let (_running, mut never_stopped) = watch::channel(false);
        let mut settings = control.settings.clone();
        let mut writing = Control {
            settings: &mut settings,
            shutdown: &mut never_stopped,
            observed: control.observed.clone(),
        };
        for _ in 0..lane.mac_calls.ready_answer_count() {
            let written = self
                .write_mac_call_reply(socket, &mut writing, lane, writes, None)
                .await;
            if !matches!(written, Ok(true)) || writes.must_discard() {
                return;
            }
        }
    }
}
