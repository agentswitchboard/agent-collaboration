//! Owns the Central work call lane: eight concurrent wire places, FIFO waiting in line,
//! call-less place reservations for approvals, deadlines, and exact socket identities.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use central_link_client::ConnectionAttempt;
use central_link_protocol::{
    CentralCall, CorrelationId, FreshCorrelationId, MacReplyExpectation, MacWorkCall,
};
use router_clock::{ClockInstant, RuntimeClock};
use state_machine_core::StateMachine;
use tokio::sync::{Notify, oneshot, watch};

use crate::{
    central_call_policy::{
        CallEvent, CallGate, CallGateEvent, CallGatePolicy, CallPhase, CallPolicy, FrameExposure,
    },
    lease_source::WorkLinkEnrollment,
    wire_write_fence::WireWriteFence,
};

pub use crate::central_call_policy::{CallEnding, CallNotReached, CallSettlement};

mod driver;
#[cfg(feature = "call-lane-test-support")]
mod fixture_calls;
mod reservation;

pub use reservation::{PendingPlaceReservation, ReservedPlace};
use reservation::{ReservationEntry, ReservationKey, ReservationState};

const CALL_CAPACITY: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CallAdmissionRefusal {
    LinkMismatch,
    RunRetiring,
    Unavailable,
    EnrollmentEnded,
}

pub enum CentralCallSubmission {
    Accepted(AcceptedCentralCall),
    RefusedByLink(CallAdmissionRefusal),
    NotReached(CallNotReached),
}

/// May submit a work call to the socket that currently owns registration.
#[derive(Clone, Default)]
pub struct CentralCallHandle(Arc<CallQueue>);

/// An observation from the call gate. Scoped enqueue rechecks it under the
/// same lock, including after a reconnect within the same enrollment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegisteredWorkLink {
    connection: ConnectionAttempt,
    enrollment: WorkLinkEnrollment,
}

impl RegisteredWorkLink {
    #[must_use]
    pub const fn enrollment(&self) -> &WorkLinkEnrollment {
        &self.enrollment
    }

    /// The physical connection that holds this registration.
    #[must_use]
    pub const fn connection(&self) -> &ConnectionAttempt {
        &self.connection
    }
}

/// A receipt for an accepted call. Its ending belongs to this connection.
pub struct AcceptedCentralCall {
    handle: CentralCallHandle,
    key: CallKey,
    reply: oneshot::Receiver<CallSettlement>,
}

impl AcceptedCentralCall {
    pub fn connection(&self) -> &ConnectionAttempt {
        &self.key.connection
    }

    pub async fn resolve(mut self) -> CallSettlement {
        (&mut self.reply)
            .await
            .unwrap_or(CallSettlement::AnswerLost(CallEnding::DriverDropped))
    }
}

impl Drop for AcceptedCentralCall {
    fn drop(&mut self) {
        self.reply.close();
        self.handle.cancel_waiter(&self.key);
    }
}

#[derive(Clone, Eq, PartialEq)]
struct CallKey {
    connection: ConnectionAttempt,
    correlation: CorrelationId,
}

struct CallEntry {
    key: CallKey,
    deadline: ClockInstant,
    phase: CallPhase,
    queued: Option<Box<CentralCall>>,
    expected: MacReplyExpectation,
    reply: oneshot::Sender<CallSettlement>,
}

enum LaneEntry {
    Call(Box<CallEntry>),
    Reservation(ReservationEntry),
}

impl LaneEntry {
    fn holds_place(&self) -> bool {
        match self {
            Self::Call(entry) => matches!(
                entry.phase,
                CallPhase::Queued | CallPhase::Writing | CallPhase::Written
            ),
            Self::Reservation(entry) => matches!(entry.state, ReservationState::Held),
        }
    }

    fn is_waiting_for(&self, connection: &ConnectionAttempt) -> bool {
        match self {
            Self::Call(entry) => {
                entry.phase == CallPhase::InLine && &entry.key.connection == connection
            }
            Self::Reservation(entry) => {
                matches!(entry.state, ReservationState::Waiting { .. })
                    && &entry.key.connection == connection
            }
        }
    }
}

struct Calls {
    gate: CallGate,
    clock: Option<Arc<dyn RuntimeClock>>,
    entries: VecDeque<LaneEntry>,
    next_reservation_id: u64,
    close_requested: Option<ConnectionAttempt>,
    link_changed_tx: watch::Sender<u64>,
    writer_changed: Arc<Notify>,
}

struct CallQueue {
    owed: crate::owed_work::OwedWork,
    state: Mutex<Calls>,
    writer_changed: Arc<Notify>,
    deadlines_changed: Notify,
    close_requested: Notify,
}

impl Default for CallQueue {
    fn default() -> Self {
        let writer_changed = Arc::new(Notify::new());
        Self {
            owed: Default::default(),
            state: Mutex::new(Calls {
                gate: CallGate::default(),
                clock: None,
                entries: VecDeque::new(),
                next_reservation_id: 0,
                close_requested: None,
                link_changed_tx: watch::channel(0).0,
                writer_changed: Arc::clone(&writer_changed),
            }),
            writer_changed,
            deadlines_changed: Notify::new(),
            close_requested: Notify::new(),
        }
    }
}

impl CallQueue {
    fn lock(&self) -> MutexGuard<'_, Calls> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Calls {
    fn registered_work_link(&self) -> Result<RegisteredWorkLink, CallAdmissionRefusal> {
        match &self.gate {
            CallGate::Open {
                connection,
                enrollment: Some(enrollment),
            } if self.close_requested.as_ref() != Some(connection) => Ok(RegisteredWorkLink {
                connection: connection.clone(),
                enrollment: enrollment.clone(),
            }),
            CallGate::Open { connection, .. }
                if self.close_requested.as_ref() == Some(connection) =>
            {
                Err(CallAdmissionRefusal::RunRetiring)
            }
            CallGate::Open { .. } | CallGate::Unavailable => Err(CallAdmissionRefusal::Unavailable),
            CallGate::EnrollmentEnded => Err(CallAdmissionRefusal::EnrollmentEnded),
        }
    }

    fn check_admission(
        &self,
        expected_link: Option<&RegisteredWorkLink>,
    ) -> Result<ConnectionAttempt, CallAdmissionRefusal> {
        match &self.gate {
            CallGate::Unavailable => Err(CallAdmissionRefusal::Unavailable),
            CallGate::EnrollmentEnded => Err(CallAdmissionRefusal::EnrollmentEnded),
            CallGate::Open {
                connection,
                enrollment,
            } => {
                if self.close_requested.as_ref() == Some(connection) {
                    return Err(CallAdmissionRefusal::RunRetiring);
                }
                if expected_link.is_some_and(|expected| {
                    &expected.connection != connection
                        || enrollment.as_ref() != Some(&expected.enrollment)
                }) {
                    return Err(CallAdmissionRefusal::LinkMismatch);
                }
                Ok(connection.clone())
            }
        }
    }

    fn mutate_link<R>(&mut self, mutate: impl FnOnce(&mut Self) -> R) -> R {
        // Requesting retirement withdraws admission immediately. Physical
        // teardown of that same link must not wake a second time.
        let before = self.registered_work_link();
        let result = mutate(self);
        let after = self.registered_work_link();
        if after != before
            && !matches!(
                (&before, &after),
                (
                    Err(CallAdmissionRefusal::RunRetiring),
                    Err(CallAdmissionRefusal::Unavailable)
                )
            )
        {
            self.link_changed_tx
                .send_modify(|seq| *seq = seq.saturating_add(1));
        }
        result
    }

    fn apply_gate(&mut self, event: CallGateEvent) {
        if let Ok((next, _)) = CallGatePolicy::transition(&self.gate, event) {
            self.gate = next;
        }
    }

    fn held_place_count(&self) -> usize {
        self.entries.iter().filter(|e| e.holds_place()).count()
    }

    /// Gives free places in FIFO order for the open, non-retiring connection.
    fn give_free_places(&mut self, queue: &Arc<CallQueue>) {
        let CallGate::Open { connection, .. } = &self.gate else {
            return;
        };
        if self.close_requested.as_ref() == Some(connection) {
            return;
        }
        let open_connection = connection.clone();
        let mut held = self.held_place_count();

        while held < CALL_CAPACITY {
            let Some(index) = self
                .entries
                .iter()
                .position(|entry| entry.is_waiting_for(&open_connection))
            else {
                break;
            };
            match self.entries.get_mut(index) {
                Some(LaneEntry::Call(entry)) => {
                    if let Ok((next, _)) =
                        CallPolicy::transition(&entry.phase, CallEvent::PlaceGranted)
                    {
                        entry.phase = next;
                        held += 1;
                        self.writer_changed.notify_one();
                    } else {
                        break;
                    }
                }
                Some(LaneEntry::Reservation(entry)) => {
                    let key = entry.key.clone();
                    let prev = std::mem::replace(&mut entry.state, ReservationState::Held);
                    let ReservationState::Waiting { ready } = prev else {
                        break;
                    };
                    if ready.is_closed() {
                        self.entries.remove(index);
                        continue;
                    }
                    let place = ReservedPlace::new(CentralCallHandle(Arc::clone(queue)), key);
                    match ready.send(place) {
                        Ok(()) => {
                            held += 1;
                        }
                        Err(mut returned) => {
                            // Disarm before drop so `ReservedPlace::drop` does not re-lock `state`.
                            returned.disarm();
                            self.entries.remove(index);
                        }
                    }
                }
                None => break,
            }
        }
    }

    /// Applies one declared `CallPolicy` transition; returns `(applied, removed)`.
    fn apply_call_only(&mut self, index: usize, event: CallEvent) -> (bool, bool) {
        let Some(LaneEntry::Call(entry)) = self.entries.get_mut(index) else {
            return (false, false);
        };
        let Ok((next, effects)) = CallPolicy::transition(&entry.phase, event) else {
            return (false, false);
        };
        entry.phase = next;
        if let Some(ending) = effects.into_iter().next()
            && let Some(LaneEntry::Call(entry)) = self.entries.remove(index)
        {
            // Remove the entry before making the outcome visible.
            let _ = entry.reply.send(ending);
            return (true, true);
        }
        (true, false)
    }

    fn apply_call(&mut self, index: usize, event: CallEvent, queue: &Arc<CallQueue>) -> bool {
        let (applied, removed) = self.apply_call_only(index, event);
        if removed {
            self.give_free_places(queue);
        }
        applied
    }

    fn expire(&mut self, now: ClockInstant, queue: &Arc<CallQueue>) -> Option<ClockInstant> {
        let mut next = None;
        let mut removed_any = false;
        for index in (0..self.entries.len()).rev() {
            let Some(LaneEntry::Call(entry)) = self.entries.get(index) else {
                continue;
            };
            // The active writer owns its deadline and evidence until it relinquishes the frame.
            if entry.phase == CallPhase::Writing {
                continue;
            }
            if now >= entry.deadline {
                let (_, removed) =
                    self.apply_call_only(index, CallEvent::End(CallEnding::Deadline));
                removed_any |= removed;
            } else {
                next = Some(next.map_or(entry.deadline, |current: ClockInstant| {
                    current.min(entry.deadline)
                }));
            }
        }
        if removed_any {
            self.give_free_places(queue);
        }
        next
    }

    fn end_attempt(
        &mut self,
        connection: &ConnectionAttempt,
        cause: CallEnding,
        queue: &Arc<CallQueue>,
    ) {
        for index in (0..self.entries.len()).rev() {
            match self.entries.get(index) {
                Some(LaneEntry::Call(entry)) if &entry.key.connection == connection => {
                    let _ = self.apply_call_only(index, CallEvent::End(cause));
                }
                Some(LaneEntry::Reservation(entry)) if &entry.key.connection == connection => {
                    self.entries.remove(index);
                }
                Some(LaneEntry::Call(_) | LaneEntry::Reservation(_)) | None => {}
            }
        }
        self.give_free_places(queue);
    }

    fn release_reservation(&mut self, key: &ReservationKey, queue: &Arc<CallQueue>) {
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| matches!(entry, LaneEntry::Reservation(r) if &r.key == key))
        {
            self.entries.remove(index);
            self.give_free_places(queue);
        }
    }

    fn cancel_waiting_reservation(&mut self, key: &ReservationKey) {
        if let Some(index) = self.entries.iter().position(|entry| {
            matches!(
                entry,
                LaneEntry::Reservation(r)
                    if &r.key == key && matches!(r.state, ReservationState::Waiting { .. })
            )
        }) {
            self.entries.remove(index);
        }
    }
}

impl CentralCallHandle {
    #[must_use]
    pub fn owed_work_slot<K: Ord + Send + 'static>(&self) -> crate::owed_work::OwedWorkSlot<K> {
        self.0.owed.slot()
    }

    #[cfg(any(test, feature = "call-lane-test-support"))]
    #[must_use]
    pub fn owed_slots_for_test(&self) -> usize {
        self.0.owed.active_count()
    }

    #[cfg(any(test, feature = "call-lane-test-support"))]
    #[must_use]
    pub fn owed_health_deadline_for_test(&self) -> Option<ClockInstant> {
        self.0.owed.health_deadline()
    }

    pub(crate) fn record_link_healthy(&self, attempt: &ConnectionAttempt, now: ClockInstant) {
        let calls = self.0.lock();
        if calls.check_admission(None).as_ref() == Ok(attempt) {
            self.0.owed.healthy(now);
        }
    }

    #[cfg(test)]
    pub(crate) fn call_phase_for_test(&self, call: &AcceptedCentralCall) -> Option<CallPhase> {
        self.0.lock().entries.iter().find_map(|entry| match entry {
            LaneEntry::Call(c) if c.key == call.key => Some(c.phase),
            LaneEntry::Call(_) | LaneEntry::Reservation(_) => None,
        })
    }

    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn in_flight_count_for_test(&self) -> usize {
        self.0.lock().held_place_count()
    }

    /// Withdraw work admission and wake the driver for that physical socket.
    pub fn request_retirement(&self, link: &RegisteredWorkLink) {
        self.0.lock().mutate_link(|calls| {
            if matches!(&calls.gate, CallGate::Open { connection, enrollment: Some(enrollment) }
                if connection == &link.connection && enrollment == &link.enrollment)
            {
                calls.close_requested = Some(link.connection.clone());
                self.0.close_requested.notify_one();
            }
        });
    }

    pub(super) async fn retirement_requested(&self, attempt: &ConnectionAttempt) {
        loop {
            let changed = self.0.close_requested.notified();
            if self.0.lock().close_requested.as_ref() == Some(attempt) {
                return;
            }
            changed.await;
        }
    }

    #[must_use]
    pub fn call_deadline(&self, budget: std::time::Duration) -> Option<ClockInstant> {
        self.0
            .lock()
            .clock
            .as_ref()
            .map(|clock| clock.monotonic_now().after(budget))
    }

    pub fn submit(&self, request: MacWorkCall, deadline: ClockInstant) -> CentralCallSubmission {
        self.submit_work(request, deadline, None, true)
    }

    #[must_use]
    pub fn subscribe_link_changes(&self) -> watch::Receiver<u64> {
        self.0.lock().link_changed_tx.subscribe()
    }

    pub fn registered_work_link(&self) -> Result<RegisteredWorkLink, CallAdmissionRefusal> {
        self.0.lock().registered_work_link()
    }

    pub fn submit_on(
        &self,
        link: &RegisteredWorkLink,
        request: MacWorkCall,
        deadline: ClockInstant,
    ) -> CentralCallSubmission {
        self.submit_work(request, deadline, Some(link), true)
    }

    fn submit_work(
        &self,
        request: MacWorkCall,
        deadline: ClockInstant,
        expected_link: Option<&RegisteredWorkLink>,
        join_line: bool,
    ) -> CentralCallSubmission {
        let mut calls = self.0.lock();
        let connection = match calls.check_admission(expected_link) {
            Ok(connection) => connection,
            Err(refusal) => return CentralCallSubmission::RefusedByLink(refusal),
        };
        let Some(clock) = calls.clock.clone() else {
            return CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable);
        };
        let now = clock.monotonic_now();
        calls.expire(now, &self.0);
        if now >= deadline {
            return CentralCallSubmission::NotReached(CallNotReached::Ended(CallEnding::Deadline));
        }
        if !join_line && calls.held_place_count() >= CALL_CAPACITY {
            return CentralCallSubmission::NotReached(CallNotReached::LaneFull);
        }
        let Ok((wire, expected)) = request.prepare() else {
            return CentralCallSubmission::NotReached(CallNotReached::InvalidFrame);
        };
        let key = CallKey {
            connection,
            correlation: FreshCorrelationId::mint_at(clock.utc_now().timestamp_millis())
                .wire_id()
                .clone(),
        };
        let (reply, received) = oneshot::channel();
        calls.entries.push_back(LaneEntry::Call(Box::new(CallEntry {
            key: key.clone(),
            deadline,
            phase: CallPhase::InLine,
            queued: Some(Box::new(wire)),
            expected,
            reply,
        })));
        calls.give_free_places(&self.0);
        self.0.deadlines_changed.notify_one();
        CentralCallSubmission::Accepted(AcceptedCentralCall {
            handle: self.clone(),
            key,
            reply: received,
        })
    }

    fn cancel_waiter(&self, key: &CallKey) {
        let mut calls = self.0.lock();
        if let Some(index) = calls.entries.iter().position(|entry| {
            matches!(
                entry,
                LaneEntry::Call(call) if &call.key == key && call.phase != CallPhase::Writing
            )
        }) {
            calls.apply_call(index, CallEvent::End(CallEnding::CallerCancelled), &self.0);
            self.0.deadlines_changed.notify_one();
        }
    }

    pub(super) fn attach_clock(&self, clock: Arc<dyn RuntimeClock>) {
        self.0.lock().clock = Some(clock);
    }

    pub(super) fn new_binding(&self) {
        self.0
            .lock()
            .mutate_link(|calls| calls.apply_gate(CallGateEvent::NewBinding));
    }

    pub(super) fn enrollment_ended(&self) {
        self.0
            .lock()
            .mutate_link(|calls| calls.apply_gate(CallGateEvent::EndEnrollment));
    }

    pub(super) fn registered(
        &self,
        connection: ConnectionAttempt,
        enrollment: Option<WorkLinkEnrollment>,
    ) {
        self.0.lock().mutate_link(|calls| {
            let before = calls.registered_work_link();
            calls.apply_gate(CallGateEvent::Registered {
                connection,
                enrollment,
            });
            let after = calls.registered_work_link();
            if after.is_ok() && after != before {
                self.0.owed.reconnected();
            }
        });
    }

    pub(super) fn retire(&self, connection: &ConnectionAttempt, cause: CallEnding) {
        let mut calls = self.0.lock();
        calls.mutate_link(|calls| {
            if calls.close_requested.as_ref() == Some(connection) {
                calls.close_requested = None;
            }
            if let CallGate::Open {
                connection: active, ..
            } = &calls.gate
                && active == connection
            {
                let event = if matches!(cause, CallEnding::EnrollmentEnded(_)) {
                    CallGateEvent::EndEnrollment
                } else {
                    CallGateEvent::Withdraw(connection.clone())
                };
                calls.apply_gate(event);
            }
        });
        calls.end_attempt(connection, cause, &self.0);
        self.0.deadlines_changed.notify_one();
    }

    /// The furthest phase of this connection's unsettled typed calls: a call on the wire
    /// (being written or awaiting Central's reply) before a queued or waiting one; `None`
    /// when no calls remain (reservations without a call are ignored).
    #[cfg(feature = "driver-waits")]
    pub(super) fn unsettled_call_phase(&self, connection: &ConnectionAttempt) -> Option<CallPhase> {
        let calls = self.0.lock();
        calls
            .entries
            .iter()
            .filter_map(|entry| match entry {
                LaneEntry::Call(call) if &call.key.connection == connection => Some(call.phase),
                LaneEntry::Call(_) | LaneEntry::Reservation(_) => None,
            })
            .max_by_key(|phase| matches!(phase, CallPhase::Writing | CallPhase::Written))
    }
}

#[cfg(test)]
#[path = "central_call_lane_test.rs"]
mod tests;
