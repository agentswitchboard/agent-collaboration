//! Connection-scoped intake and handler table for Central-to-Mac calls.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll},
};

use central_link_client::{
    ConnectionAttempt, IncomingMacCall, MacCallAnswerReceiver, MacCallOutcome, MacCallResponse,
    RegisteredConnection,
};
use central_link_protocol::{
    CorrelationId, HandledMacCalls, LinkCallRefusal, MacCall, MacCallAddress, MacCallKind,
};
use state_machine_core::StateMachine;
use tokio::sync::Notify;
use workspace_ids::MachineId;

pub use crate::mac_call_policy::MAX_OPEN_APPROVAL_NOTICES;
use crate::mac_call_policy::{
    MAX_OPEN_MAC_CALLS, MAX_SEEN_MAC_CALLS, MacCallEvent, MacCallPhase, MacCallPolicy,
};

/// Cloneable user handle for taking Central-to-Mac calls handed over by the link driver.
#[derive(Clone)]
pub struct MacCallHandle {
    handled_calls: HandledMacCalls,
    intake: Arc<MacCallIntake>,
}

impl MacCallHandle {
    pub(super) fn new(handled_calls: HandledMacCalls, intake: Arc<MacCallIntake>) -> Self {
        Self {
            handled_calls,
            intake,
        }
    }

    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn idle_for_test() -> Self {
        Self {
            handled_calls: HandledMacCalls::default(),
            intake: Arc::new(MacCallIntake::default()),
        }
    }

    /// The fixed call kinds this lane announces on every connection.
    #[must_use]
    pub fn handled_calls(&self) -> &HandledMacCalls {
        &self.handled_calls
    }

    /// Take the next waiting Central-to-Mac call from the currently registered connection.
    /// Returns `None` once the owning link lane is dropped.
    pub async fn next_call(&self) -> Option<IncomingMacCall> {
        self.intake.next_call().await
    }

    /// Non-blocking take of the next waiting call on the currently registered connection.
    #[must_use]
    pub fn try_next_call(&self) -> Option<IncomingMacCall> {
        self.intake.try_next_call()
    }

    /// Stops this lane taking calls for good: every call still waiting is refused
    /// `UnknownCall`, and every later call is handed back to its feeder, which refuses it on
    /// the live link instead of queueing it here.
    pub fn close_permanently(&self) {
        self.intake.close_permanently();
    }
}

/// Sender half for forwarding partitioned `IncomingMacCall`s to a dedicated `MacCallHandle`.
pub struct MacCallFeeder(Arc<MacCallIntake>);

/// Creates a paired feeder and handle for routing subsets of Central-to-Mac calls cleanly.
#[must_use]
pub fn mac_call_channel(handled_calls: HandledMacCalls) -> (MacCallFeeder, MacCallHandle) {
    let intake = Arc::new(MacCallIntake::default());
    (
        MacCallFeeder(Arc::clone(&intake)),
        MacCallHandle::new(handled_calls, intake),
    )
}

impl MacCallFeeder {
    /// Forwards an admitted call onto the handle. A call the handle cannot take (another
    /// connection's, a full queue, or a closed handle) comes back with its answer, so the
    /// caller settles it instead of dropping it and closing a live link.
    pub fn forward(&self, call: IncomingMacCall) -> Result<(), Box<IncomingMacCall>> {
        let connection = call.connection.admitted().connection.clone();
        self.0.enqueue(&connection, call)
    }

    /// Opens or switches the active connection slot for forwarded calls.
    pub fn open_connection(&self, connection: ConnectionAttempt) {
        self.0.open(connection);
    }

    /// Drops any untaken forwarded calls for a closed connection.
    pub fn close_connection(&self, connection: &ConnectionAttempt) {
        self.0.close_connection(connection);
    }
}

impl Drop for MacCallFeeder {
    fn drop(&mut self) {
        self.0.close_permanently();
    }
}

struct WaitingMacCalls {
    connection: ConnectionAttempt,
    queue: VecDeque<IncomingMacCall>,
}

#[derive(Default)]
struct MacCallIntakeState {
    open: Option<WaitingMacCalls>,
    closed_permanently: bool,
}

/// Waiting calls of the currently registered connection, linearized against withdrawal.
#[derive(Default)]
pub(super) struct MacCallIntake {
    state: Mutex<MacCallIntakeState>,
    changed: Notify,
}

impl MacCallIntake {
    fn lock(&self) -> MutexGuard<'_, MacCallIntakeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn open(&self, connection: ConnectionAttempt) {
        let mut state = self.lock();
        if state.closed_permanently {
            return;
        }
        state.open = Some(WaitingMacCalls {
            connection,
            queue: VecDeque::new(),
        });
        drop(state);
        self.changed.notify_waiters();
    }

    /// Queues `call` for its connection, or hands it back untouched.
    pub(super) fn enqueue(
        &self,
        connection: &ConnectionAttempt,
        call: IncomingMacCall,
    ) -> Result<(), Box<IncomingMacCall>> {
        let mut state = self.lock();
        let Some(open) = state
            .open
            .as_mut()
            .filter(|open| &open.connection == connection)
        else {
            return Err(Box::new(call));
        };
        if open.queue.len() >= MAX_OPEN_MAC_CALLS {
            return Err(Box::new(call));
        }
        open.queue.push_back(call);
        drop(state);
        self.changed.notify_one();
        Ok(())
    }

    /// Settle every untaken waiting call for this exact connection so nothing waits across
    /// reconnects. A connection that is still live writes each `UnknownCall` and stays open; a
    /// dead one has nobody to answer.
    pub(super) fn close_connection(&self, connection: &ConnectionAttempt) {
        let discarded = {
            let mut state = self.lock();
            if state
                .open
                .as_ref()
                .is_some_and(|open| &open.connection == connection)
            {
                state.open.take()
            } else {
                None
            }
        };
        refuse_untaken(discarded);
    }

    pub(super) fn close_permanently(&self) {
        let discarded = {
            let mut state = self.lock();
            state.closed_permanently = true;
            state.open.take()
        };
        refuse_untaken(discarded);
        self.changed.notify_waiters();
    }

    fn try_next_call(&self) -> Option<IncomingMacCall> {
        self.lock()
            .open
            .as_mut()
            .and_then(|open| open.queue.pop_front())
    }

    async fn next_call(&self) -> Option<IncomingMacCall> {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            // Register this waiter before inspecting state so `notify_waiters()`
            // in `close_permanently()` can never race ahead and drop the wakeup.
            notified.as_mut().enable();
            {
                let mut state = self.lock();
                if let Some(open) = state.open.as_mut()
                    && let Some(call) = open.queue.pop_front()
                {
                    return Some(call);
                }
                if state.closed_permanently {
                    return None;
                }
            }
            notified.await;
        }
    }
}

/// Every call a closing lane still held is answered `UnknownCall` rather than dropped: a
/// dropped answer closes a live link, a refused one does not.
fn refuse_untaken(discarded: Option<WaitingMacCalls>) {
    for call in discarded.into_iter().flat_map(|waiting| waiting.queue) {
        let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
    }
}

/// Decision made by the connection's handler table for one arriving Central-to-Mac call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MacCallArrival {
    Duplicate,
    HandedOver,
    Refuse(LinkCallRefusal),
    CloseConnection,
}

/// Per-connection table tracking live calls and a bounded history of settled calls.
#[derive(Default)]
pub(super) struct MacCallTable {
    seen: BTreeMap<CorrelationId, MacCallPhase>,
    settled_order: VecDeque<CorrelationId>,
    open_count: usize,
    /// The open calls that are `ApprovalNotice`s; never more than `MAX_OPEN_APPROVAL_NOTICES`.
    open_notices: BTreeSet<CorrelationId>,
    pending_receivers: Vec<(CorrelationId, MacCallAnswerReceiver)>,
    ready_answers: VecDeque<(CorrelationId, MacCallResponse)>,
    /// The notice whose answer is being written, if the write in progress is a notice's: it
    /// holds a notice slot again should its write be given up untouched.
    writing_notice: Option<CorrelationId>,
    dropped: Option<CorrelationId>,
}

impl MacCallTable {
    fn apply(&mut self, correlation_id: &CorrelationId, event: MacCallEvent) -> bool {
        let Some(phase) = self.seen.get_mut(correlation_id) else {
            return false;
        };
        let Ok((next, _)) = MacCallPolicy::transition(phase, event) else {
            return false;
        };
        *phase = next;
        if next == MacCallPhase::Written {
            self.settled_order.push_back(correlation_id.clone());
        }
        true
    }

    fn make_room_for_call(&mut self) -> bool {
        while self.seen.len() >= MAX_SEEN_MAC_CALLS {
            let Some(oldest) = self.settled_order.pop_front() else {
                return false;
            };
            if matches!(
                self.seen.get(&oldest),
                Some(MacCallPhase::Refused | MacCallPhase::Written)
            ) {
                self.seen.remove(&oldest);
            }
        }
        true
    }

    fn record_refused(
        &mut self,
        correlation_id: CorrelationId,
        reason: LinkCallRefusal,
    ) -> MacCallArrival {
        let Ok((phase, _)) =
            MacCallPolicy::transition(&MacCallPhase::Unseen, MacCallEvent::RefuseByLink)
        else {
            return MacCallArrival::CloseConnection;
        };
        self.settled_order.push_back(correlation_id.clone());
        self.seen.insert(correlation_id, phase);
        MacCallArrival::Refuse(reason)
    }

    /// Admit an unknown-name call wrapper on a registered connection (rows 2–4).
    pub(super) fn admit_unknown_call(&mut self, correlation_id: CorrelationId) -> MacCallArrival {
        if self.seen.contains_key(&correlation_id) {
            return MacCallArrival::Duplicate;
        }
        if !self.make_room_for_call() {
            return MacCallArrival::CloseConnection;
        }
        self.record_refused(correlation_id, LinkCallRefusal::UnknownCall)
    }

    /// Admit a decoded Central-to-Mac call on a registered connection (rows 2–7). The order is
    /// fixed (`approvals/R51`, `R52`): duplicate, seen bound, unannounced kind, physical target
    /// (machine, and run for an ending), the notice cap, then the shared open limit. A notice
    /// past the cap is refused `CentralFault` and keeps the link open; even a refused notice
    /// spends one seen correlation.
    pub(super) fn admit_call(
        &mut self,
        correlation_id: CorrelationId,
        registered: RegisteredConnection,
        request: Box<MacCall>,
        handled_calls: &HandledMacCalls,
        machine_id: &MachineId,
        intake: &MacCallIntake,
    ) -> MacCallArrival {
        if self.seen.contains_key(&correlation_id) {
            return MacCallArrival::Duplicate;
        }
        if !self.make_room_for_call() {
            return MacCallArrival::CloseConnection;
        }
        if !request
            .announceable_kind()
            .is_some_and(|kind| handled_calls.contains(kind))
        {
            return self.record_refused(correlation_id, LinkCallRefusal::UnknownCall);
        }
        let address = MacCallAddress::from(request.as_ref());
        if !address.matches_mac_and_run(machine_id, registered.router_run()) {
            return self.record_refused(correlation_id, LinkCallRefusal::WrongTarget);
        }
        let notice = matches!(
            request.announceable_kind(),
            Some(MacCallKind::ApprovalNotice)
        );
        if notice && self.open_notices.len() >= MAX_OPEN_APPROVAL_NOTICES {
            log::debug!("refusing ApprovalNotice past {MAX_OPEN_APPROVAL_NOTICES} open notices");
            return self.record_refused(correlation_id, LinkCallRefusal::CentralFault);
        }
        if self.open_count >= MAX_OPEN_MAC_CALLS {
            log::debug!("closing Central link after reaching {MAX_OPEN_MAC_CALLS} open Mac calls");
            return MacCallArrival::CloseConnection;
        }
        let connection = registered.admitted().connection.clone();
        let (incoming, receiver) = IncomingMacCall::pair(registered, request);
        if intake.enqueue(&connection, incoming).is_err() {
            return MacCallArrival::CloseConnection;
        }
        let Ok((phase, _)) =
            MacCallPolicy::transition(&MacCallPhase::Unseen, MacCallEvent::HandOver)
        else {
            return MacCallArrival::CloseConnection;
        };
        self.seen.insert(correlation_id.clone(), phase);
        self.open_count += 1;
        if notice {
            self.open_notices.insert(correlation_id.clone());
        }
        self.pending_receivers.push((correlation_id, receiver));
        MacCallArrival::HandedOver
    }

    /// How many open calls are `ApprovalNotice`s.
    #[cfg(test)]
    pub(super) fn open_notice_count(&self) -> usize {
        self.open_notices.len()
    }

    /// How many calls hold an open slot.
    #[cfg(any(test, feature = "driver-waits"))]
    pub(super) fn open_call_count(&self) -> usize {
        self.open_count
    }

    /// Poll every pending handler answer, registering the task waker without spinning on ready answers.
    pub(super) fn poll_receivers(&mut self, cx: &mut Context<'_>) {
        let mut index = 0;
        while let Some((_, receiver)) = self.pending_receivers.get_mut(index) {
            match receiver.poll_outcome(cx) {
                Poll::Ready(outcome) => {
                    let (correlation_id, _) = self.pending_receivers.remove(index);
                    self.record_outcome(correlation_id, outcome);
                }
                Poll::Pending => index += 1,
            }
        }
    }

    /// Non-blocking check for any handler answer that has completed or been dropped.
    pub(super) fn try_poll_dropped(&mut self) -> bool {
        let mut index = 0;
        while let Some((_, receiver)) = self.pending_receivers.get_mut(index) {
            if let Some(outcome) = receiver.try_recv() {
                let (correlation_id, _) = self.pending_receivers.remove(index);
                self.record_outcome(correlation_id, outcome);
            } else {
                index += 1;
            }
        }
        self.dropped.is_some()
    }

    fn record_outcome(&mut self, correlation_id: CorrelationId, outcome: MacCallOutcome) {
        match outcome {
            MacCallOutcome::Answered(reply) => {
                self.ready_answers
                    .push_back((correlation_id, MacCallResponse::Answered(reply)));
            }
            MacCallOutcome::Refused(reason) => {
                self.ready_answers
                    .push_back((correlation_id, MacCallResponse::Refused(reason)));
            }
            MacCallOutcome::Dropped => {
                if self.apply(&correlation_id, MacCallEvent::AnswerDropped) {
                    self.open_count = self.open_count.saturating_sub(1);
                    self.open_notices.remove(&correlation_id);
                }
                self.dropped.get_or_insert(correlation_id);
            }
        }
    }

    #[must_use]
    pub(super) fn has_dropped(&self) -> bool {
        self.dropped.is_some()
    }

    #[must_use]
    pub(super) fn has_ready_answer(&self) -> bool {
        !self.ready_answers.is_empty()
    }

    /// How many given answers wait to be written.
    #[must_use]
    pub(super) fn ready_answer_count(&self) -> usize {
        self.ready_answers.len()
    }

    /// Transition the next ready answer from `HandedOver` to `Writing` and release its open slot.
    pub(super) fn begin_write(&mut self) -> Option<(CorrelationId, MacCallResponse)> {
        let (correlation_id, response) = self.ready_answers.pop_front()?;
        if !self.apply(&correlation_id, MacCallEvent::BeginWrite) {
            return None;
        }
        self.open_count = self.open_count.saturating_sub(1);
        self.writing_notice = self
            .open_notices
            .remove(&correlation_id)
            .then(|| correlation_id.clone());
        Some((correlation_id, response))
    }

    /// The write begun for `correlation_id` was given up before the transport accepted any of
    /// its bytes (a stop or a settings change interrupted it while the sink was not ready):
    /// the answer goes back first in line, holding its open slot again, so the next write of
    /// ready answers (the stop's flush) still sends it.
    pub(super) fn write_untouched(
        &mut self,
        correlation_id: CorrelationId,
        response: MacCallResponse,
    ) {
        if !self.apply(&correlation_id, MacCallEvent::WriteUntouched) {
            return;
        }
        self.open_count += 1;
        if self.writing_notice.as_ref() == Some(&correlation_id) {
            self.open_notices.insert(correlation_id.clone());
        }
        self.writing_notice = None;
        self.ready_answers.push_front((correlation_id, response));
    }

    pub(super) fn write_flushed(&mut self, correlation_id: &CorrelationId) {
        let _ = self.apply(correlation_id, MacCallEvent::FlushCompleted);
    }

    pub(super) fn write_not_flushed(&mut self, correlation_id: &CorrelationId) {
        let _ = self.apply(correlation_id, MacCallEvent::WriteNotFlushed);
    }
}

impl Drop for MacCallTable {
    fn drop(&mut self) {
        for phase in self.seen.values_mut() {
            if let Ok((next, _)) = MacCallPolicy::transition(phase, MacCallEvent::ConnectionEnded) {
                *phase = next;
            }
        }
        self.open_count = 0;
        self.open_notices.clear();
        self.pending_receivers.clear();
        self.ready_answers.clear();
    }
}

#[cfg(test)]
#[path = "mac_call_lane_test.rs"]
mod tests;

#[cfg(test)]
#[path = "mac_call_notice_cap_test.rs"]
mod notice_cap_tests;
