//! One session's obligations across publishers. The oldest outstanding write
//! stays visible even when a later batch is already on disk or shown.
#![deny(clippy::wildcard_enum_match_arm)]

use crate::RecordingBehindReason;
use crate::save_machine::{
    GiveUpReason, SaveAttempt, SaveEnd, SaveEvent, SaveMachine, SaveRefusal, SaveState,
};
use router_clock::ClockInstant;
use state_machine_core::StateMachine;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SaveStatus {
    pub unsaved: usize,
    /// Upper bound including writes whose driver ended before the receipt arrived.
    pub lost: usize,
    pub oldest_unsaved_ms: u64,
    /// The oldest batch waiting to retry supplies the cause, even if an earlier batch is untried.
    pub trouble: Option<RecordingBehindReason>,
}

/// An in-memory position, ordered by intake time. The ordinal distinguishes
/// batches taken at the same instant, even across a change of session task.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct SaveKey {
    started: ClockInstant,
    ordinal: u128,
}

/// A retiring door owns this prefix. Keep its loss count without retaining ended keys.
pub(crate) struct SaveMark {
    before: u128,
    lost: AtomicUsize,
}

enum Unconfirmed {
    /// A draft might open a record or only update live text. Staging decides.
    Candidate,
    Batch(SaveState),
}

/// Moving a key to the saved set keeps status reads independent of the number
/// of reader offers that have yet to settle. Endings leave both collections.
#[derive(Default)]
pub(crate) struct SaveBook {
    next_ordinal: u128,
    unsaved: BTreeMap<SaveKey, Unconfirmed>,
    awaiting_readers: BTreeSet<SaveKey>,
    lost: usize,
    marks: Vec<Weak<SaveMark>>,
}

impl SaveBook {
    pub(crate) fn take(&mut self, started: ClockInstant) -> SaveKey {
        self.insert(started, Unconfirmed::Batch(SaveState::default()))
    }

    pub(crate) fn reserve_candidate(&mut self, started: ClockInstant) -> SaveKey {
        self.insert(started, Unconfirmed::Candidate)
    }

    fn insert(&mut self, started: ClockInstant, batch: Unconfirmed) -> SaveKey {
        let key = SaveKey {
            started,
            ordinal: self.next_ordinal,
        };
        self.next_ordinal += 1;
        self.unsaved.insert(key, batch);
        key
    }

    /// Returns true only when staging found records and started their machine.
    pub(crate) fn resolve_candidate(&mut self, key: SaveKey, has_records: bool) -> bool {
        let Some(slot @ Unconfirmed::Candidate) = self.unsaved.get_mut(&key) else {
            return false;
        };
        if has_records {
            *slot = Unconfirmed::Batch(SaveState::default());
        } else {
            self.unsaved.remove(&key);
        }
        has_records
    }

    pub(crate) fn writing(&mut self, key: SaveKey) -> Option<SaveAttempt> {
        let attempt = self.state(key)?.attempt()?;
        self.apply(key, SaveEvent::Begin(attempt))
            .then_some(attempt)
    }

    pub(crate) fn saved(&mut self, key: SaveKey, attempt: SaveAttempt) -> bool {
        self.apply(key, SaveEvent::Confirmed(attempt))
    }

    pub(crate) fn retry(
        &mut self,
        key: SaveKey,
        attempt: SaveAttempt,
        reason: RecordingBehindReason,
    ) -> bool {
        self.apply(key, SaveEvent::FileTrouble(attempt, reason))
    }

    pub(crate) fn refused(&mut self, key: SaveKey, reason: SaveRefusal) -> bool {
        let Some(attempt) = self.state(key).and_then(SaveState::attempt) else {
            return false;
        };
        self.refused_attempt(key, attempt, reason)
    }

    pub(crate) fn refused_attempt(
        &mut self,
        key: SaveKey,
        attempt: SaveAttempt,
        reason: SaveRefusal,
    ) -> bool {
        self.apply(key, SaveEvent::Refused(attempt, reason))
    }

    pub(crate) fn give_up(&mut self, key: SaveKey, reason: GiveUpReason) -> bool {
        self.apply(key, SaveEvent::GiveUp(reason))
    }

    pub(crate) fn shown(&mut self, key: SaveKey) -> bool {
        self.apply(key, SaveEvent::Shown)
    }

    pub(crate) fn not_shown(&mut self, key: SaveKey) -> bool {
        self.apply(key, SaveEvent::NotShown)
    }

    /// An absent key has already ended. A confirmed save can only lose its reader offer.
    pub(crate) fn end_dropped(&mut self, key: SaveKey) -> Option<GiveUpReason> {
        self.resolve_candidate(key, true);
        let reason = match self.state(key)? {
            SaveState::Waiting { .. } => GiveUpReason::SaveDriverCrashed,
            SaveState::Writing(_) => GiveUpReason::SaveDriverCrashedOutcomeUnknown,
            SaveState::Saved => {
                self.not_shown(key);
                return None;
            }
            SaveState::Ended(_) => return None,
        };
        self.give_up(key, reason).then_some(reason)
    }

    fn state(&self, key: SaveKey) -> Option<SaveState> {
        match self.unsaved.get(&key) {
            Some(Unconfirmed::Candidate) => None,
            Some(Unconfirmed::Batch(state)) => Some(*state),
            None => self
                .awaiting_readers
                .contains(&key)
                .then_some(SaveState::Saved),
        }
    }

    fn apply(&mut self, key: SaveKey, event: SaveEvent) -> bool {
        let Some(current) = self.state(key) else {
            return false;
        };
        let Ok((next, _)) = SaveMachine::transition(&current, event) else {
            return false;
        };
        match next {
            SaveState::Waiting { .. } | SaveState::Writing(_) => {
                self.unsaved.insert(key, Unconfirmed::Batch(next));
            }
            SaveState::Saved => {
                self.unsaved.remove(&key);
                self.awaiting_readers.insert(key);
            }
            SaveState::Ended(SaveEnd::Shown | SaveEnd::SavedNotShown) => {
                self.awaiting_readers.remove(&key);
            }
            SaveState::Ended(SaveEnd::Refused(_) | SaveEnd::GivenUp(_)) => {
                self.unsaved.remove(&key);
                self.lost += 1;
                self.marks.retain(|weak| {
                    let Some(mark) = weak.upgrade() else {
                        return false;
                    };
                    if key.ordinal < mark.before {
                        mark.lost.fetch_add(1, Ordering::Relaxed);
                    }
                    true
                });
            }
        }
        true
    }

    pub(crate) fn status(&self, now: ClockInstant) -> SaveStatus {
        Self::summarize(now, self.unsaved.iter(), self.unsaved.len(), self.lost)
    }

    pub(crate) fn mark(&mut self) -> Arc<SaveMark> {
        let mark = Arc::new(SaveMark {
            before: self.next_ordinal,
            lost: AtomicUsize::new(self.lost),
        });
        self.marks.retain(|weak| weak.strong_count() != 0);
        self.marks.push(Arc::downgrade(&mark));
        mark
    }

    pub(crate) fn settled_before(&self, mark: &SaveMark) -> bool {
        !self
            .unsaved
            .keys()
            .chain(&self.awaiting_readers)
            .any(|key| key.ordinal < mark.before)
    }

    pub(crate) fn status_before(&self, mark: &SaveMark, now: ClockInstant) -> SaveStatus {
        let entries = self
            .unsaved
            .iter()
            .filter(|(key, _)| key.ordinal < mark.before);
        let count = entries.clone().count();
        Self::summarize(now, entries, count, mark.lost.load(Ordering::Relaxed))
    }

    fn summarize<'a>(
        now: ClockInstant,
        entries: impl Iterator<Item = (&'a SaveKey, &'a Unconfirmed)>,
        unsaved: usize,
        lost: usize,
    ) -> SaveStatus {
        let mut entries = entries.peekable();
        let oldest_unsaved_ms = entries.peek().map_or(0, |(key, _)| {
            let age = now.saturating_duration_since(key.started);
            u64::try_from(age.as_millis()).unwrap_or(u64::MAX)
        });
        SaveStatus {
            unsaved,
            lost,
            oldest_unsaved_ms,
            trouble: entries.find_map(|(_, entry)| {
                if let Unconfirmed::Batch(SaveState::Waiting { trouble, .. }) = entry {
                    *trouble
                } else {
                    None
                }
            }),
        }
    }

    pub(crate) fn has_unsaved(&self) -> bool {
        !self.unsaved.is_empty()
    }

    pub(crate) fn pending_count(&self) -> usize {
        self.unsaved.len() + self.awaiting_readers.len()
    }

    pub(crate) fn oldest(&self) -> Option<ClockInstant> {
        self.unsaved.first_key_value().map(|(key, _)| key.started)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.unsaved.is_empty() && self.awaiting_readers.is_empty()
    }
}

#[cfg(test)]
#[path = "save_book_test.rs"]
mod tests;
