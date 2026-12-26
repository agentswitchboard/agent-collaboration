//! Owns the eight accepted work calls, their deadlines, and their exact socket identities.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use central_link_client::ConnectionAttempt;
use central_link_protocol::{
    CentralCall, CentralCallReply, CorrelationId, FreshCorrelationId, MacReplyExpectation,
    MacWorkCall, TypedCallResult,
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

#[cfg(feature = "call-lane-test-support")]
mod fixture_calls;

const CALL_CAPACITY: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CallAdmissionRefusal {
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

struct Calls {
    gate: CallGate,
    clock: Option<Arc<dyn RuntimeClock>>,
    entries: VecDeque<CallEntry>,
    close_requested: Option<ConnectionAttempt>,
    activity: watch::Sender<()>,
    link_changed_tx: watch::Sender<u64>,
    capacity_freed_tx: watch::Sender<u64>,
}

impl Default for Calls {
    fn default() -> Self {
        Self {
            gate: CallGate::default(),
            clock: None,
            entries: VecDeque::new(),
            close_requested: None,
            capacity_freed_tx: watch::channel(0).0,
            activity: watch::channel(()).0,
            link_changed_tx: watch::channel(0).0,
        }
    }
}

#[derive(Default)]
struct CallQueue {
    state: Mutex<Calls>,
    writer_changed: Notify,
    deadlines_changed: Notify,
    close_requested: Notify,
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
            CallGate::Open { .. } | CallGate::Unavailable => Err(CallAdmissionRefusal::Unavailable),
            CallGate::EnrollmentEnded => Err(CallAdmissionRefusal::EnrollmentEnded),
        }
    }

    fn mutate_link<R>(&mut self, mutate: impl FnOnce(&mut Self) -> R) -> R {
        let before = self.registered_work_link();
        let result = mutate(self);
        if self.registered_work_link() != before {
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

    fn apply_call(&mut self, index: usize, event: CallEvent) -> bool {
        let Some(entry) = self.entries.get_mut(index) else {
            return false;
        };
        let Ok((next, effects)) = CallPolicy::transition(&entry.phase, event) else {
            return false;
        };
        entry.phase = next;
        if let Some(ending) = effects.into_iter().next()
            && let Some(entry) = self.entries.remove(index)
        {
            // The entry is the only slot. Remove it before making the outcome visible.
            let _ = entry.reply.send(ending);
            self.capacity_freed_tx
                .send_modify(|seq| *seq = seq.saturating_add(1));
        }
        true
    }

    fn expire(&mut self, now: ClockInstant) -> Option<ClockInstant> {
        let mut next = None;
        for index in (0..self.entries.len()).rev() {
            let Some(entry) = self.entries.get(index) else {
                continue;
            };
            // The active writer owns its deadline and evidence until it relinquishes the frame.
            if entry.phase == CallPhase::Writing {
                continue;
            }
            if now >= entry.deadline {
                self.apply_call(index, CallEvent::End(CallEnding::Deadline));
            } else {
                next = Some(next.map_or(entry.deadline, |current: ClockInstant| {
                    current.min(entry.deadline)
                }));
            }
        }
        next
    }

    fn end_attempt(&mut self, connection: &ConnectionAttempt, cause: CallEnding) {
        for index in (0..self.entries.len()).rev() {
            if self
                .entries
                .get(index)
                .is_some_and(|entry| &entry.key.connection == connection)
            {
                self.apply_call(index, CallEvent::End(cause));
            }
        }
    }
}

impl CentralCallHandle {
    /// Subscribes to monotonic notifications emitted whenever an in-flight call slot frees up.
    #[must_use]
    pub fn subscribe_capacity_freed(&self) -> watch::Receiver<u64> {
        self.0.lock().capacity_freed_tx.subscribe()
    }

    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn in_flight_count_for_test(&self) -> usize {
        self.0.lock().entries.len()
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

    pub fn submit(&self, request: MacWorkCall, deadline: ClockInstant) -> CentralCallSubmission {
        self.submit_work(request, deadline, None)
    }

    #[must_use]
    pub fn subscribe_link_changes(&self) -> watch::Receiver<u64> {
        self.0.lock().link_changed_tx.subscribe()
    }

    /// Only admitted incoming calls and correlated answers prove the carrier is responsive.
    pub fn subscribe_work_activity(&self) -> watch::Receiver<()> {
        self.0.lock().activity.subscribe()
    }

    pub(super) fn incoming_work(&self) {
        self.0.lock().activity.send_replace(());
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
        self.submit_work(request, deadline, Some(link))
    }

    fn submit_work(
        &self,
        request: MacWorkCall,
        deadline: ClockInstant,
        expected_link: Option<&RegisteredWorkLink>,
    ) -> CentralCallSubmission {
        let mut calls = self.0.lock();
        let connection = match &calls.gate {
            CallGate::Unavailable => {
                return CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable);
            }
            CallGate::EnrollmentEnded => {
                return CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::EnrollmentEnded);
            }
            CallGate::Open {
                connection,
                enrollment,
            } => {
                if calls.close_requested.as_ref() == Some(connection) {
                    return CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable);
                }
                if expected_link.is_some_and(|expected| {
                    &expected.connection != connection
                        || enrollment.as_ref() != Some(&expected.enrollment)
                }) {
                    return CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable);
                }
                connection.clone()
            }
        };
        let Some(clock) = calls.clock.clone() else {
            return CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable);
        };
        let now = clock.monotonic_now();
        calls.expire(now);
        if now >= deadline {
            return CentralCallSubmission::NotReached(CallNotReached::Ended(CallEnding::Deadline));
        }
        if calls.entries.len() >= CALL_CAPACITY {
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
        calls.entries.push_back(CallEntry {
            key: key.clone(),
            deadline,
            phase: CallPhase::Queued,
            queued: Some(Box::new(wire)),
            expected,
            reply,
        });
        self.0.writer_changed.notify_one();
        self.0.deadlines_changed.notify_one();
        CentralCallSubmission::Accepted(AcceptedCentralCall {
            handle: self.clone(),
            key,
            reply: received,
        })
    }

    fn cancel_waiter(&self, key: &CallKey) {
        let mut calls = self.0.lock();
        if let Some(index) = calls
            .entries
            .iter()
            .position(|entry| &entry.key == key && entry.phase != CallPhase::Writing)
        {
            calls.apply_call(index, CallEvent::End(CallEnding::CallerCancelled));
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
            calls.apply_gate(CallGateEvent::Registered {
                connection,
                enrollment,
            })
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
        calls.end_attempt(connection, cause);
        self.0.deadlines_changed.notify_one();
    }

    /// The furthest phase of this connection's unsettled typed calls: a call on the wire
    /// (being written or awaiting Central's reply) before a merely queued one; `None` when
    /// every call is settled, since a settled call leaves the queue.
    #[cfg(feature = "driver-waits")]
    pub(super) fn unsettled_call_phase(&self, connection: &ConnectionAttempt) -> Option<CallPhase> {
        let calls = self.0.lock();
        let phases = calls
            .entries
            .iter()
            .filter(|entry| &entry.key.connection == connection);
        phases
            .map(|entry| entry.phase)
            .max_by_key(|phase| *phase != CallPhase::Queued)
    }

    pub(super) async fn watch_deadlines(&self, clock: &dyn RuntimeClock) {
        loop {
            let changed = self.0.deadlines_changed.notified();
            let next = self.0.lock().expire(clock.monotonic_now());
            if let Some(deadline) = next {
                tokio::select! {
                    () = changed => {},
                    () = clock.sleep_until(deadline) => {},
                }
            } else {
                changed.await;
            }
        }
    }

    pub(super) async fn ready_to_write(&self, attempt: &ConnectionAttempt) {
        loop {
            let changed = self.0.writer_changed.notified();
            if self
                .0
                .lock()
                .entries
                .iter()
                .any(|entry| entry.phase == CallPhase::Queued && &entry.key.connection == attempt)
            {
                return;
            }
            changed.await;
        }
    }

    pub(super) fn begin_write<'socket>(
        &self,
        connection: &ConnectionAttempt,
        now: ClockInstant,
        fence: &'socket WireWriteFence,
    ) -> Option<CallWrite<'socket>> {
        let mut calls = self.0.lock();
        calls.expire(now);
        if calls.close_requested.as_ref() == Some(connection)
            || !matches!(&calls.gate, CallGate::Open { connection: current, .. } if current == connection)
        {
            return None;
        }
        let index = calls.entries.iter().position(|entry| {
            entry.phase == CallPhase::Queued && &entry.key.connection == connection
        })?;
        if !calls.apply_call(index, CallEvent::BeginWrite) {
            return None;
        }
        let entry = calls.entries.get_mut(index)?;
        let request = entry.queued.take()?;
        Some(CallWrite {
            handle: self.clone(),
            key: entry.key.clone(),
            deadline: entry.deadline,
            request: Some(request),
            fence,
            finished: false,
        })
    }

    pub(super) fn answer(
        &self,
        attempt: &ConnectionAttempt,
        correlation: &CorrelationId,
        result: TypedCallResult<CentralCallReply>,
        now: ClockInstant,
    ) {
        let mut calls = self.0.lock();
        calls.expire(now);
        let Some(index) = calls.entries.iter().position(|entry| {
            entry.phase == CallPhase::Written
                && &entry.key.connection == attempt
                && &entry.key.correlation == correlation
        }) else {
            log::debug!("ignored Central work reply without a waiter on its connection");
            return;
        };
        let Some(entry) = calls.entries.get(index) else {
            return;
        };
        let event = match result {
            TypedCallResult::Answered { reply } => match entry.expected.check(reply) {
                Ok(checked) => {
                    if matches!(&calls.gate, CallGate::Open { connection, enrollment: Some(enrollment) }
                        if connection == attempt && !checked.matches_machine(&enrollment.machine_id))
                    {
                        log::debug!("ignored Central session reply for a different machine");
                        return;
                    }
                    CallEvent::Answered(Box::new(checked))
                }
                Err(mismatch) => {
                    log::debug!("ignored mismatched Central work reply: {mismatch}");
                    return;
                }
            },
            TypedCallResult::Refused { reason } => CallEvent::RefusedByCentral(reason),
        };
        // A fault settles this call but must not rearm other parked reports.
        if !matches!(
            &event,
            CallEvent::RefusedByCentral(central_link_protocol::LinkCallRefusal::CentralFault)
        ) {
            calls.activity.send_replace(());
        }
        calls.apply_call(index, event);
        self.0.deadlines_changed.notify_one();
    }
}

/// The active writer alone can finish the call during framing or a partially written frame.
pub(super) struct CallWrite<'socket> {
    handle: CentralCallHandle,
    key: CallKey,
    pub(super) deadline: ClockInstant,
    pub(super) request: Option<Box<CentralCall>>,
    fence: &'socket WireWriteFence,
    finished: bool,
}

impl CallWrite<'_> {
    pub(super) fn correlation(&self) -> &CorrelationId {
        &self.key.correlation
    }

    pub(super) fn flushed(mut self) {
        self.settle(CallEvent::FlushCompleted);
    }

    pub(super) fn ended(mut self, cause: CallEnding) {
        self.finish_with_evidence(cause);
    }

    fn finish_with_evidence(&mut self, cause: CallEnding) {
        let exposure = if self.fence.crossed() {
            FrameExposure::PossiblyWritten
        } else {
            FrameExposure::Unwritten
        };
        self.settle(CallEvent::WriteEnded { exposure, cause });
    }

    fn settle(&mut self, event: CallEvent) {
        let mut calls = self.handle.0.lock();
        if let Some(index) = calls.entries.iter().position(|entry| entry.key == self.key) {
            calls.apply_call(index, event);
            if calls.entries.get(index).is_some_and(|entry| {
                entry.key == self.key
                    && entry.phase == CallPhase::Written
                    && entry.reply.is_closed()
            }) {
                calls.apply_call(index, CallEvent::End(CallEnding::CallerCancelled));
            }
        }
        self.finished = true;
        self.handle.0.deadlines_changed.notify_one();
    }
}

impl Drop for CallWrite<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.finish_with_evidence(CallEnding::DriverDropped);
        }
    }
}

#[cfg(test)]
#[path = "central_call_lane_test.rs"]
mod tests;
