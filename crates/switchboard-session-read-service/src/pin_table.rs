//! Page pins (R52, A16, A17): memory-only leases on a session history cut at one saved event.
//!
//! The pin keeps its event number, last item place and shared queue summaries in memory.
//! No pin is written to the log.
//! A pin holds no SQLite transaction; a page under it reads each item's newest body at or
//! before its event. A pin lasts a fixed time from when it was taken and using it never
//! extends it. One connection holds at most a few pins and the Router a bounded number in all;
//! the next is refused. A pin is honoured only on the connection, for the person and the
//! session, that took it.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use router_clock::ClockInstant;
use switchboard_session_log::SessionLogKey;
use workspace_ids::{PersonId, PinId, SessionReadAddress};

use crate::captured_position::CapturedPosition;
use crate::read_limits::ReadLimits;
use crate::revocation_gate::ReleaseFence;

/// One reader connection; its pins go when it closes.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ConnectionId(pub(crate) u64);

/// What a pin binds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PinnedCut {
    pub(crate) connection: ConnectionId,
    pub(crate) person_id: PersonId,
    pub(crate) address: SessionReadAddress,
    pub(crate) log_key: SessionLogKey,
    pub(crate) position: CapturedPosition,
    pub(crate) fence: ReleaseFence,
    pub(crate) expires_at: ClockInstant,
}

/// Why a pin was not taken.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PinRefusal {
    ConnectionFull,
    RouterFull,
}

/// What looking a pin up found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PinLookup {
    /// No such pin for this connection, person and session.
    Missing,
    /// The pin passed its fixed expiry; it is gone now.
    Expired,
    Found(Box<PinnedCut>),
}

#[derive(Default)]
pub(crate) struct PinTable {
    pins: Mutex<BTreeMap<PinId, PinnedCut>>,
}

impl PinTable {
    /// Takes a pin, after dropping every expired one.
    pub(crate) fn take(
        &self,
        pin_id: PinId,
        cut: PinnedCut,
        now: ClockInstant,
        limits: &ReadLimits,
    ) -> Result<PinId, PinRefusal> {
        let mut pins = self.pins.lock().unwrap_or_else(PoisonError::into_inner);
        pins.retain(|_, pinned| pinned.expires_at > now);
        if pins.len() >= limits.pins_total {
            return Err(PinRefusal::RouterFull);
        }
        let held = pins
            .values()
            .filter(|pinned| pinned.connection == cut.connection)
            .count();
        if held >= limits.pins_per_connection {
            return Err(PinRefusal::ConnectionFull);
        }
        pins.insert(pin_id.clone(), cut);
        Ok(pin_id)
    }

    /// The pin `pin_id`, if this connection took it for this person and session.
    pub(crate) fn find(
        &self,
        pin_id: &PinId,
        connection: ConnectionId,
        person_id: &PersonId,
        address: &SessionReadAddress,
        now: ClockInstant,
    ) -> PinLookup {
        let mut pins = self.pins.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(pinned) = pins.get(pin_id) else {
            return PinLookup::Missing;
        };
        if pinned.connection != connection
            || pinned.person_id != *person_id
            || pinned.address.session_ref() != address.session_ref()
        {
            return PinLookup::Missing;
        }
        if pinned.expires_at <= now {
            pins.remove(pin_id);
            return PinLookup::Expired;
        }
        PinLookup::Found(Box::new(pinned.clone()))
    }

    /// Takes a pin for a fresh page that has not been answered yet. It counts against the caps
    /// at once, and is given back when the reservation drops unless the page is delivered.
    pub(crate) fn reserve(
        &self,
        pin_id: PinId,
        cut: PinnedCut,
        now: ClockInstant,
        limits: &ReadLimits,
    ) -> Result<PinReservation<'_>, PinRefusal> {
        let pin_id = self.take(pin_id, cut, now, limits)?;
        Ok(PinReservation {
            table: self,
            pin_id,
            delivered: false,
        })
    }

    fn give_back(&self, pin_id: &PinId) {
        self.pins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(pin_id);
    }

    /// Drops every pin of a closed connection.
    pub(crate) fn release_connection(&self, connection: ConnectionId) {
        self.pins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, pinned| pinned.connection != connection);
    }
}

/// A fresh page's pin while its page is being read and released. Unless the page reaches the
/// reader, the pin is given back when this drops: on a too-large item, a store error, a refused
/// release, or a call dropped at its deadline.
pub(crate) struct PinReservation<'table> {
    table: &'table PinTable,
    pin_id: PinId,
    delivered: bool,
}

impl PinReservation<'_> {
    pub(crate) fn pin_id(&self) -> &PinId {
        &self.pin_id
    }

    /// The page was delivered: the reader holds the pin now.
    pub(crate) fn delivered(mut self) {
        self.delivered = true;
    }
}

impl Drop for PinReservation<'_> {
    fn drop(&mut self) {
        if !self.delivered {
            self.table.give_back(&self.pin_id);
        }
    }
}

#[cfg(test)]
#[path = "pin_table_test.rs"]
mod tests;
