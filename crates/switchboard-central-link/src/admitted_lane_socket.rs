//! Interpret the admitted-lane policy and own its event permits for one socket.

use std::{
    collections::{BTreeSet, VecDeque},
    future::{Future, pending},
    pin::pin,
    sync::Arc,
};

use central_link_client::{
    AdmittedConnection, ClientEvent, ConnectionAttempt, LinkLaneEvent, LinkLocalFault,
    RegisteredConnection, UntouchedCommand, ValidatedDeliveryOffer, link_frame_answer_deadline,
};
use central_link_protocol::{CorrelationId, HandledMacCalls, MacCall, MachineLinkCloseCode};
use router_clock::{ClockInstant, RuntimeClock};
use state_machine_core::{StateMachine, StateMachineResult};
use tokio::sync::{mpsc, oneshot, watch};
use workspace_ids::{MachineId, TicketAuthoritySyncId};

use crate::{
    admitted_lane_policy::{
        AdmittedLanePolicy, LaneEffect, LaneInput, LaneResult, LaneState, SocketReply,
    },
    central_call_lane::{CallEnding, CentralCallHandle},
    lease_source::WorkLinkEnrollment,
    link_lane::{CommandIntake, LaneRequest, LinkLaneOwner},
    mac_call_lane::{MacCallArrival, MacCallIntake, MacCallTable},
    ticket_authority_lane::TicketAuthoritySink,
    wire_write_fence::WireWriteFence,
};

const CONNECTION_CORRELATION_LIMIT: usize = 4096;

pub(super) type EventPermit = mpsc::OwnedPermit<LinkLaneEvent>;

pub(super) enum ReadAdmission {
    AwaitingWelcome,
    AwaitingEventSpace {
        events: mpsc::Sender<LinkLaneEvent>,
        slots: usize,
    },
    Admitted(mpsc::Sender<LinkLaneEvent>),
}

pub(super) struct AdmittedSocketLane<'fence> {
    write_fence: &'fence WireWriteFence,
    state: LaneState,
    admitted: watch::Sender<Option<AdmittedConnection>>,
    registered: watch::Sender<Option<RegisteredConnection>>,
    registration_correlation: Option<CorrelationId>,
    pub(super) calls: CentralCallHandle,
    handled_mac_calls: HandledMacCalls,
    mac_call_intake: Arc<MacCallIntake>,
    pub(super) mac_calls: MacCallTable,
    call_ending: CallEnding,
    intake: Arc<CommandIntake>,
    events: mpsc::Sender<LinkLaneEvent>,
    pending_admission: Option<AdmittedConnection>,
    withdrawal: Option<EventPermit>,
    local_fault: Option<LinkLocalFault>,
    operation: Option<PendingOperation>,
    recent_correlations: VecDeque<CorrelationId>,
    used_correlations: BTreeSet<CorrelationId>,
    /// The Host's ticket authority receiver, and the sync session open on this socket.
    pub(super) ticket_authority: Option<Arc<dyn TicketAuthoritySink>>,
    pub(super) ticket_sync: Option<TicketAuthoritySyncId>,
}

struct PendingOperation {
    settle_before: Option<ClockInstant>,
    correlations: Vec<CorrelationId>,
    settled: oneshot::Sender<LaneResult>,
}

pub(super) enum FrameOffer {
    Queued {
        wire: String,
        send_before: ClockInstant,
        settle_before: Option<ClockInstant>,
    },
    Declined,
}

impl<'fence> AdmittedSocketLane<'fence> {
    pub(super) fn new(owner: &LinkLaneOwner, write_fence: &'fence WireWriteFence) -> Self {
        Self {
            write_fence,
            state: LaneState::WaitingForAdmission,
            admitted: owner.admitted.clone(),
            registered: owner.registered.clone(),
            registration_correlation: None,
            calls: owner.calls.clone(),
            handled_mac_calls: owner.handled_mac_calls.clone(),
            mac_call_intake: owner.mac_call_intake.clone(),
            mac_calls: MacCallTable::default(),
            call_ending: CallEnding::DriverDropped,
            intake: owner.intake.clone(),
            events: owner.events.clone(),
            pending_admission: None,
            withdrawal: None,
            local_fault: None,
            operation: None,
            recent_correlations: VecDeque::new(),
            used_correlations: BTreeSet::new(),
            ticket_authority: owner.ticket_authority.clone(),
            ticket_sync: None,
        }
    }

    fn apply(&mut self, input: LaneInput) -> bool {
        self.apply_transition(AdmittedLanePolicy::transition(&self.state, input))
    }

    fn apply_transition(&mut self, transition: StateMachineResult<AdmittedLanePolicy>) -> bool {
        let Ok((state, effects)) = transition else {
            return false;
        };
        self.state = state;
        for LaneEffect::Settle(result) in effects {
            if let Some(operation) = self.operation.take() {
                // Only one operation can own this lane. Its IDs stay with it until
                // settlement, so a rolling history never displaces a live command.
                for id in operation.correlations {
                    if self.recent_correlations.len() == CONNECTION_CORRELATION_LIMIT
                        && let Some(oldest) = self.recent_correlations.pop_front()
                    {
                        self.used_correlations.remove(&oldest);
                    }
                    self.used_correlations.insert(id.clone());
                    self.recent_correlations.push_back(id);
                }
                let _ = operation.settled.send(result);
            }
        }
        true
    }

    pub(super) fn admit(&mut self, admitted: AdmittedConnection) -> bool {
        self.pending_admission = Some(admitted);
        self.publish_admission()
    }

    pub(super) fn publish_admission(&mut self) -> bool {
        if self.events.is_closed() {
            return false;
        }
        if self.pending_admission.is_none() || self.events.capacity() < 2 {
            return true;
        }
        let Ok(withdrawal) = self.events.clone().try_reserve_owned() else {
            return true;
        };
        let Ok(admission) = self.events.clone().try_reserve_owned() else {
            return true;
        };
        let Some(admitted) = self.pending_admission.take() else {
            return false;
        };
        if !self.apply(LaneInput::Admit(admitted.clone())) {
            return false;
        }

        // Only this socket publishes. Holding the withdrawal permit makes
        // termination lossless even with a full delivery queue.
        self.withdrawal = Some(withdrawal);
        self.intake
            .open(admitted.connection.clone(), self.write_fence.clock());
        self.admitted.send_replace(Some(admitted.clone()));
        admission.send(LinkLaneEvent::ConnectionAdmitted(admitted));
        true
    }

    pub(super) fn read_admission(&self) -> ReadAdmission {
        if self.pending_admission.is_some() {
            ReadAdmission::AwaitingEventSpace {
                events: self.events.clone(),
                slots: 2,
            }
        } else if self.is_admitted() && self.events.capacity() == 0 {
            ReadAdmission::AwaitingEventSpace {
                events: self.events.clone(),
                slots: 1,
            }
        } else if self.is_admitted() {
            ReadAdmission::Admitted(self.events.clone())
        } else {
            ReadAdmission::AwaitingWelcome
        }
    }

    pub(super) fn can_read_without_delay(&self) -> bool {
        self.pending_admission.is_none() && (!self.is_admitted() || self.events.capacity() != 0)
    }

    pub(super) fn mark_local_fault(&mut self, cause: LinkLocalFault) {
        tracing::warn!(?cause, "Central link local fault");
        self.local_fault = Some(cause);
    }

    pub(super) fn wait_for_delivery_stall<'clock>(
        &self,
        clock: &'clock dyn RuntimeClock,
        deadline: Option<ClockInstant>,
    ) -> impl Future<Output = ()> + use<'clock> {
        let pressure = deadline.map(|deadline| (self.events.clone(), deadline));
        async move {
            if let Some((events, deadline)) = pressure {
                clock.sleep_until(deadline).await;
                if events.capacity() == 0 {
                    return;
                }
            }
            pending::<()>().await;
        }
    }

    pub(super) fn deliver(
        &self,
        event: ClientEvent,
        permit: Option<EventPermit>,
        clock: &dyn RuntimeClock,
    ) -> bool {
        let (
            Some(admitted),
            Some(permit),
            ClientEvent::Deliver {
                message,
                sender,
                time_left,
                target_generation,
            },
        ) = (self.state.admitted(), permit, event)
        else {
            return false;
        };
        let Ok(offer) = ValidatedDeliveryOffer::new(message, time_left) else {
            return false;
        };
        let offer = offer.with_target_generation(target_generation);
        permit.send(LinkLaneEvent::Deliver {
            connection: admitted.connection.clone(),
            arrived_at: clock.utc_now(),
            offer,
            sender,
        });
        true
    }

    pub(super) fn can_offer(&self) -> bool {
        self.state.can_offer()
    }

    pub(super) fn is_admitted(&self) -> bool {
        self.state.admitted().is_some()
    }

    pub(super) fn admitted_connection(&self) -> Option<&AdmittedConnection> {
        self.state.admitted()
    }

    pub(super) fn handled_mac_calls(&self) -> &HandledMacCalls {
        &self.handled_mac_calls
    }

    pub(super) fn is_registered(&self, attempt: &ConnectionAttempt) -> bool {
        self.registered
            .borrow()
            .as_ref()
            .is_some_and(|registered| &registered.admitted().connection == attempt)
    }

    pub(super) fn registered_connection(
        &self,
        attempt: &ConnectionAttempt,
    ) -> Option<RegisteredConnection> {
        self.registered
            .borrow()
            .as_ref()
            .filter(|registered| &registered.admitted().connection == attempt)
            .cloned()
    }

    pub(super) fn admit_unknown_mac_call(
        &mut self,
        correlation_id: CorrelationId,
    ) -> MacCallArrival {
        self.mac_calls.admit_unknown_call(correlation_id)
    }

    pub(super) fn admit_mac_call(
        &mut self,
        correlation_id: CorrelationId,
        registered: RegisteredConnection,
        request: Box<MacCall>,
        machine_id: &MachineId,
    ) -> MacCallArrival {
        self.mac_calls.admit_call(
            correlation_id,
            registered,
            request,
            &self.handled_mac_calls,
            machine_id,
            &self.mac_call_intake,
        )
    }

    pub(super) fn publish_registered(
        &mut self,
        registered: RegisteredConnection,
        correlation: &CorrelationId,
        enrollment: Option<WorkLinkEnrollment>,
    ) {
        self.registration_correlation = Some(correlation.clone());
        let connection = registered.admitted().connection.clone();
        // A reader of this watch may submit work while it holds its read guard.
        // Take the watch lock first, then linearize the call gate and incoming
        // waiting-call intake under their locks.
        self.registered.send_modify(|current| {
            self.calls.registered(connection.clone(), enrollment);
            self.mac_call_intake.open(connection);
            *current = Some(registered);
        });
    }

    /// Refuses `UnknownCall` every admitted call this connection still has waiting in the
    /// intake, untaken by any handler, so the stop's flush writes those refusals on the live
    /// link. Later arrivals are handed back to their feeder. Dropping the lane does it again,
    /// harmlessly.
    pub(super) fn close_mac_call_intake(&self) {
        if let Some(admitted) = self.state.admitted() {
            self.mac_call_intake.close_connection(&admitted.connection);
        }
    }

    pub(super) fn registration_answered_as(&self, correlation: &CorrelationId) -> bool {
        self.registration_correlation.as_ref() == Some(correlation)
    }

    pub(super) fn observed_carrier_close(&mut self, code: Option<MachineLinkCloseCode>) {
        self.call_ending = CallEnding::CarrierClosed(code);
    }

    pub(super) fn finish_call_attempt(&mut self, ending: Option<CallEnding>) {
        self.call_ending = if let Some(ending) = ending {
            ending
        } else if self.local_fault.is_some() {
            CallEnding::DeliveryConsumerStalled
        } else if self.call_ending == CallEnding::DriverDropped {
            CallEnding::TransportLost
        } else {
            self.call_ending
        };
    }

    pub(super) fn reply_deadline(&self) -> Option<ClockInstant> {
        self.state.reply_deadline()
    }

    pub(super) fn expire(&mut self, now: ClockInstant) {
        if self
            .reply_deadline()
            .is_some_and(|deadline| now >= deadline)
        {
            self.apply(LaneInput::Elapsed { now });
        }
    }

    pub(super) async fn keeping_reply_deadline<Output>(
        &mut self,
        clock: &dyn RuntimeClock,
        write: impl Future<Output = Output>,
    ) -> Output {
        let Some(deadline) = self.reply_deadline() else {
            return write.await;
        };
        let mut write = pin!(write);
        tokio::select! {
            biased;
            () = clock.sleep_until(deadline) => self.expire(clock.monotonic_now()),
            output = &mut write => return output,
        }
        write.await
    }

    pub(super) fn reply(
        &mut self,
        connection: &ConnectionAttempt,
        reply: SocketReply,
        now: ClockInstant,
        clock: &dyn RuntimeClock,
    ) {
        self.apply_transition(AdmittedLanePolicy::transition_with_reply_clock(
            &self.state,
            LaneInput::Reply {
                connection: connection.clone(),
                reply,
                now,
            },
            |_| clock.monotonic_now(),
        ));
    }

    pub(super) fn offer(&mut self, request: LaneRequest, now: ClockInstant) -> FrameOffer {
        let LaneRequest {
            claim,
            connection,
            send_before,
            settle_before,
            wire,
            expected,
            settled,
        } = request;
        if settled.is_closed() || !claim.take() {
            // The submitter stopped waiting while this command sat in the
            // queue. Nothing can observe its answer, so it never reaches the
            // wire and the lane moves on to the next command.
            return FrameOffer::Declined;
        }
        if !self.state.can_offer()
            || !self
                .state
                .admitted()
                .is_some_and(|admitted| admitted.connection == connection)
        {
            reject_offer(settled, UntouchedCommand::ConnectionUnavailable);
            return FrameOffer::Declined;
        }
        if now >= send_before {
            reject_offer(settled, UntouchedCommand::SendWindowElapsed);
            return FrameOffer::Declined;
        }
        let correlations = expected.correlations();
        if correlations
            .iter()
            .any(|id| self.used_correlations.contains(id))
            || !self.apply(LaneInput::Offer {
                connection,
                expected,
            })
        {
            reject_offer(settled, UntouchedCommand::InvalidFrame);
            return FrameOffer::Declined;
        }
        self.operation = Some(PendingOperation {
            settle_before,
            correlations,
            settled,
        });
        FrameOffer::Queued {
            wire,
            send_before,
            settle_before,
        }
    }

    pub(super) fn start_write(&mut self) -> bool {
        self.apply(LaneInput::WriteStarted)
    }

    pub(super) fn reject_write(&mut self, cause: UntouchedCommand) {
        self.apply(LaneInput::WriteRejected { cause });
    }

    pub(super) fn finish_write(&mut self, write_began_at: ClockInstant, flushed_at: ClockInstant) {
        if let Some(operation) = &self.operation {
            let mut deadline = link_frame_answer_deadline(write_began_at, flushed_at);
            if let Some(settle_before) = operation.settle_before {
                deadline = deadline.min(settle_before);
            }
            self.apply(LaneInput::WriteFlushed { deadline });
            if flushed_at >= deadline {
                self.expire(flushed_at);
            }
        }
    }
}

fn reject_offer(settled: oneshot::Sender<LaneResult>, cause: UntouchedCommand) {
    let _ = settled.send(LaneResult::Untouched(cause));
}

impl Drop for AdmittedSocketLane<'_> {
    fn drop(&mut self) {
        // This is the fence that linearizes retirement against enqueue. The
        // owner drains the receiver after the socket scope returns.
        self.intake.close();
        if let Some(admitted) = self.state.admitted() {
            let connection = admitted.connection.clone();
            // Cancellation can drop the writer before the driver observes its
            // result. Retire the lane with the transport's first-byte evidence.
            if self.write_fence.crossed() {
                self.start_write();
            }
            self.registered.send_if_modified(|current| {
                self.calls.retire(&connection, self.call_ending);
                self.mac_call_intake.close_connection(&connection);
                current.take().is_some()
            });
            self.admitted.send_replace(None);
            self.apply(LaneInput::Close {
                connection: connection.clone(),
            });
            if let Some(withdrawal) = self.withdrawal.take() {
                let event = match self.local_fault {
                    Some(cause) => LinkLaneEvent::ConnectionFaulted { connection, cause },
                    None => LinkLaneEvent::ConnectionNotAdmitted { connection },
                };
                withdrawal.send(event);
            }
        }
    }
}
#[cfg(test)]
#[path = "admitted_lane_socket_test.rs"]
mod tests;
