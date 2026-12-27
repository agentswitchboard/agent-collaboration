//! Call-less FIFO place reservations for approval custody (`T-0166`).
//!
//! Approvals must not hand a request over before a wire place is theirs, so they wait in the
//! same line as ordinary calls via [`PendingPlaceReservation`] and take ownership of one place
//! via [`ReservedPlace`]. Dropping either returns the place and wakes the next entry in line.

use central_link_client::ConnectionAttempt;
use central_link_protocol::{FreshCorrelationId, MacWorkCall};
use router_clock::ClockInstant;
use state_machine_core::StateMachine;
use tokio::sync::oneshot;

use super::{
    CallAdmissionRefusal, CallEnding, CallEntry, CallEvent, CallKey, CallNotReached, CallPhase,
    CallPolicy, CentralCallHandle, CentralCallSubmission, LaneEntry, RegisteredWorkLink,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ReservationKey {
    pub(super) id: u64,
    pub(super) connection: ConnectionAttempt,
}

pub(super) enum ReservationState {
    Waiting {
        ready: oneshot::Sender<ReservedPlace>,
    },
    Held,
}

pub(super) struct ReservationEntry {
    pub(super) key: ReservationKey,
    pub(super) state: ReservationState,
}

/// A wire place held in the Central call lane for one approval call.
///
/// Consuming it via [`CentralCallHandle::submit_with_place`] swaps this place into the call's
/// `Queued` slot in place. Dropping it unused releases the place and gives it to the next entry
/// waiting in line.
pub struct ReservedPlace {
    handle: CentralCallHandle,
    key: ReservationKey,
    armed: bool,
}

impl ReservedPlace {
    pub(super) const fn new(handle: CentralCallHandle, key: ReservationKey) -> Self {
        Self {
            handle,
            key,
            armed: true,
        }
    }

    pub(super) const fn key(&self) -> &ReservationKey {
        &self.key
    }

    pub(super) fn disarm(&mut self) {
        self.armed = false;
    }

    #[must_use]
    pub const fn connection(&self) -> &ConnectionAttempt {
        &self.key.connection
    }
}

impl Drop for ReservedPlace {
    fn drop(&mut self) {
        if self.armed {
            self.armed = false;
            self.handle.release_reserved_place(&self.key);
        }
    }
}

/// A waiter standing in the Central call lane without a call yet.
///
/// Resolves to `Some(ReservedPlace)` when its FIFO turn reaches one of the eight places on its
/// open connection, or `None` if that connection retires before its turn comes.
pub struct PendingPlaceReservation {
    handle: CentralCallHandle,
    pub(super) key: ReservationKey,
    pub(super) ready: oneshot::Receiver<ReservedPlace>,
}

impl PendingPlaceReservation {
    pub(super) const fn new(
        handle: CentralCallHandle,
        key: ReservationKey,
        ready: oneshot::Receiver<ReservedPlace>,
    ) -> Self {
        Self { handle, key, ready }
    }

    #[must_use]
    pub const fn connection(&self) -> &ConnectionAttempt {
        &self.key.connection
    }

    /// Waits for this reservation's turn or the end of its connection.
    pub async fn wait(mut self) -> Option<ReservedPlace> {
        (&mut self.ready).await.ok()
    }

    /// Polls for this reservation's turn without consuming the waiter (for `tokio::select!`).
    pub async fn recv(&mut self) -> Option<ReservedPlace> {
        (&mut self.ready).await.ok()
    }
}

impl Drop for PendingPlaceReservation {
    fn drop(&mut self) {
        self.ready.close();
        // If `give_free_places` already delivered a `ReservedPlace` into the oneshot, extract
        // and drop it so `ReservedPlace::drop` frees the held place and wakes the next waiter.
        if let Ok(place) = self.ready.try_recv() {
            drop(place);
        }
        self.handle.cancel_waiting_reservation(&self.key);
    }
}

impl CentralCallHandle {
    /// Approval-only: accepts the call only when a place is free right now; never joins the line.
    pub fn submit_if_place_free(
        &self,
        link: &RegisteredWorkLink,
        request: MacWorkCall,
        deadline: ClockInstant,
    ) -> CentralCallSubmission {
        self.submit_work(request, deadline, Some(link), false)
    }

    /// Approval-only: joins the FIFO line without a call and yields a [`ReservedPlace`] on its turn.
    pub fn reserve_place(
        &self,
        link: &RegisteredWorkLink,
    ) -> Result<PendingPlaceReservation, CallAdmissionRefusal> {
        let mut calls = self.0.lock();
        let connection = calls.check_admission(Some(link))?;
        if let Some(clock) = calls.clock.clone() {
            calls.expire(clock.monotonic_now(), &self.0);
        }
        calls.next_reservation_id = calls.next_reservation_id.saturating_add(1);
        let key = ReservationKey {
            id: calls.next_reservation_id,
            connection,
        };
        let (ready_tx, ready_rx) = oneshot::channel();
        calls
            .entries
            .push_back(LaneEntry::Reservation(ReservationEntry {
                key: key.clone(),
                state: ReservationState::Waiting { ready: ready_tx },
            }));
        calls.give_free_places(&self.0);
        Ok(PendingPlaceReservation::new(self.clone(), key, ready_rx))
    }

    /// Approval-only: turns a held [`ReservedPlace`] into this call's `Queued` slot in place.
    /// If the call cannot be admitted, the reserved place is released for the next waiter.
    pub fn submit_with_place(
        &self,
        mut place: ReservedPlace,
        link: &RegisteredWorkLink,
        request: MacWorkCall,
        deadline: ClockInstant,
    ) -> CentralCallSubmission {
        let mut calls = self.0.lock();
        let key_ref = place.key().clone();
        let connection = match calls.check_admission(Some(link)) {
            Ok(connection) if connection == key_ref.connection => connection,
            Ok(_) => {
                place.disarm();
                calls.release_reservation(&key_ref, &self.0);
                return CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable);
            }
            Err(refusal) => {
                place.disarm();
                calls.release_reservation(&key_ref, &self.0);
                return CentralCallSubmission::RefusedByLink(refusal);
            }
        };
        let Some(clock) = calls.clock.clone() else {
            place.disarm();
            calls.release_reservation(&key_ref, &self.0);
            return CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable);
        };
        let now = clock.monotonic_now();
        calls.expire(now, &self.0);
        let Some(pos) = calls.entries.iter().position(|entry| {
            matches!(
                entry,
                LaneEntry::Reservation(r)
                    if r.key == key_ref && matches!(r.state, ReservationState::Held)
            )
        }) else {
            place.disarm();
            return CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable);
        };
        if now >= deadline {
            place.disarm();
            calls.release_reservation(&key_ref, &self.0);
            return CentralCallSubmission::NotReached(CallNotReached::Ended(CallEnding::Deadline));
        }
        let Ok((wire, expected)) = request.prepare() else {
            place.disarm();
            calls.release_reservation(&key_ref, &self.0);
            return CentralCallSubmission::NotReached(CallNotReached::InvalidFrame);
        };
        let call_key = CallKey {
            connection,
            correlation: FreshCorrelationId::mint_at(clock.utc_now().timestamp_millis())
                .wire_id()
                .clone(),
        };
        let (reply, received) = oneshot::channel();
        let Ok((queued_phase, _)) =
            CallPolicy::transition(&CallPhase::InLine, CallEvent::PlaceGranted)
        else {
            place.disarm();
            calls.release_reservation(&key_ref, &self.0);
            return CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable);
        };
        let Some(slot) = calls.entries.get_mut(pos) else {
            place.disarm();
            calls.release_reservation(&key_ref, &self.0);
            return CentralCallSubmission::RefusedByLink(CallAdmissionRefusal::Unavailable);
        };
        *slot = LaneEntry::Call(Box::new(CallEntry {
            key: call_key.clone(),
            deadline,
            phase: queued_phase,
            queued: Some(Box::new(wire)),
            expected,
            reply,
        }));
        place.disarm();
        calls.writer_changed.notify_one();
        self.0.deadlines_changed.notify_one();
        CentralCallSubmission::Accepted(super::AcceptedCentralCall {
            handle: self.clone(),
            key: call_key,
            reply: received,
        })
    }

    pub(super) fn release_reserved_place(&self, key: &ReservationKey) {
        self.0.lock().release_reservation(key, &self.0);
    }

    pub(super) fn cancel_waiting_reservation(&self, key: &ReservationKey) {
        self.0.lock().cancel_waiting_reservation(key);
    }
}
