//! The room open stages hold (R60, M19): a stage reserves its manifest's whole length before
//! "staging" is answered, against one stage's bound and the totals of its sender, its session
//! and every session. The owners' `stages` maps are the one truth of which stages are open;
//! this book only counts them, so every stage leaving a map gives its room back here, and a
//! reconcile against a session's map returns any room a removal did not.
//!
//! The book is behind a plain mutex that is never held across an `.await`, and it names
//! nothing of the command owner, so the owner and its steps can share it without a cycle.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use switchboard_session_log::SessionLogKey;
use workspace_ids::PersonId;

/// The bounds a new stage's reservation is checked against.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StageCaps {
    pub(crate) per_stage: u64,
    pub(crate) per_sender: u64,
    pub(crate) per_session: u64,
    pub(crate) global: u64,
}

/// Why a stage could not reserve its room. Nothing was reserved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReservationRefused {
    /// The one stage is larger than any stage may be.
    StageTooLarge,
    /// Its sender's, its session's or every session's open stages leave too little room.
    NoRoom,
}

/// One open stage's reservation.
struct Reservation {
    session: SessionLogKey,
    sender: String,
    bytes: u64,
    expires_at_ms: u64,
}

/// One open stage's place in the book, as it is reserved.
pub(crate) struct StageClaim<'claim> {
    pub(crate) stage_id: &'claim str,
    pub(crate) session: &'claim SessionLogKey,
    pub(crate) sender: &'claim PersonId,
    pub(crate) bytes: u64,
    pub(crate) expires_at_ms: u64,
}

#[derive(Default)]
struct ReservationBook {
    by_stage: BTreeMap<String, Reservation>,
    per_sender: BTreeMap<String, u64>,
    per_session: BTreeMap<SessionLogKey, u64>,
    global: u64,
}

impl ReservationBook {
    fn reserve(
        &mut self,
        caps: StageCaps,
        claim: &StageClaim<'_>,
    ) -> Result<(), ReservationRefused> {
        if claim.bytes > caps.per_stage {
            return Err(ReservationRefused::StageTooLarge);
        }
        let sender = claim.sender.as_str();
        let sender_total = self.per_sender.get(sender).copied().unwrap_or(0);
        let session_total = self.per_session.get(claim.session).copied().unwrap_or(0);
        let fits = |total: u64, cap: u64| total.saturating_add(claim.bytes) <= cap;
        if !fits(sender_total, caps.per_sender)
            || !fits(session_total, caps.per_session)
            || !fits(self.global, caps.global)
        {
            return Err(ReservationRefused::NoRoom);
        }
        // A stage id is minted once; a second claim under one id would count its room twice.
        self.release(claim.stage_id);
        *self.per_sender.entry(sender.to_owned()).or_default() += claim.bytes;
        *self.per_session.entry(claim.session.clone()).or_default() += claim.bytes;
        self.global = self.global.saturating_add(claim.bytes);
        self.by_stage.insert(
            claim.stage_id.to_owned(),
            Reservation {
                session: claim.session.clone(),
                sender: sender.to_owned(),
                bytes: claim.bytes,
                expires_at_ms: claim.expires_at_ms,
            },
        );
        Ok(())
    }

    fn release(&mut self, stage_id: &str) -> bool {
        let Some(reservation) = self.by_stage.remove(stage_id) else {
            return false;
        };
        give_back(&mut self.per_sender, reservation.sender, reservation.bytes);
        give_back(
            &mut self.per_session,
            reservation.session,
            reservation.bytes,
        );
        self.global = self.global.saturating_sub(reservation.bytes);
        true
    }

    fn release_where(&mut self, released: impl Fn(&str, &Reservation) -> bool) {
        let stage_ids: Vec<String> = self
            .by_stage
            .iter()
            .filter(|(stage_id, reservation)| released(stage_id, reservation))
            .map(|(stage_id, _)| stage_id.clone())
            .collect();
        for stage_id in stage_ids {
            self.release(&stage_id);
        }
    }
}

fn give_back<Key: Ord>(totals: &mut BTreeMap<Key, u64>, key: Key, bytes: u64) {
    if let Some(total) = totals.get_mut(&key) {
        *total = total.saturating_sub(bytes);
        if *total == 0 {
            totals.remove(&key);
        }
    }
}

/// The room every open stage on this Router holds.
#[derive(Default)]
pub(crate) struct StageReservations {
    book: Mutex<ReservationBook>,
}

impl StageReservations {
    fn book(&self) -> std::sync::MutexGuard<'_, ReservationBook> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reserves `claim.bytes` for one new stage, or refuses with nothing reserved.
    pub(crate) fn reserve(
        &self,
        caps: StageCaps,
        claim: &StageClaim<'_>,
    ) -> Result<(), ReservationRefused> {
        self.book().reserve(caps, claim)
    }

    /// Gives back one stage's room; `false` when it held none.
    pub(crate) fn release(&self, stage_id: &str) -> bool {
        self.book().release(stage_id)
    }

    /// Gives back the room of every stage that expired at or before `now_ms`: an expired stage
    /// is never admitted, whichever session holds it.
    pub(crate) fn release_expired(&self, now_ms: u64) {
        self.book()
            .release_where(|_, reservation| reservation.expires_at_ms <= now_ms);
    }

    /// Gives back the room of every stage of `session` that its owner no longer holds open.
    pub(crate) fn release_unless_open(&self, session: &SessionLogKey, open: impl Fn(&str) -> bool) {
        self.book().release_where(|stage_id, reservation| {
            reservation.session == *session && !open(stage_id)
        });
    }
}

#[cfg(test)]
#[path = "stage_reservations_test.rs"]
mod tests;
