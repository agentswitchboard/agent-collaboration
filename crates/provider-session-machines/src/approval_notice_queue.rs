#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The busy parent's approval-notice queue (`approvals/R53`, DEL-15 Flow A), as a pure state
//! machine with no I/O.
//!
//! While a parent's run is busy, notices for it are kept here: at most 64 distinct request ids
//! per run, with `overflowed` set once one more arrived. The queue is pinned to the exact run
//! (owner and generation) it was filled for. At the next idle boundary the whole batch is taken
//! for one prompt; notices that arrive meanwhile start a fresh batch for the same run. A busy
//! race hands the taken batch back and it merges with the fresh one inside the same cap. An
//! accepted batch also settles every fresh arrival it already named, so a duplicate offered
//! while the prompt was out never wakes the run a second time. Any other drain ending clears
//! only the taken batch: Central still holds every request, pullable with `approval_list` and
//! re-offered on reconnect, so nothing is retried here.
//!
//! A queue belongs to one run. When the session's run is replaced, the replaced run's queue,
//! and any batch it has out, is dropped: it never reaches the replacement, and it never
//! discards the replacement's queue. A notice that arrives late for an earlier run than the
//! queue's own is refused, never kept over it.
//!
//! Nothing here is durable: Central alone owns unread notice debt (`approvals/D40`). The Host
//! holds the queue behind its lock and runs the watcher and prompts it calls for
//! (`REVIEW.md` R004: session policy lives with the session machines, not in the Host).

use std::collections::BTreeMap;

/// The most distinct request ids one run's busy queue holds.
pub const MAX_BUSY_NOTICES: usize = 64;

/// One batch of distinct request ids, in arrival order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoticeBatch<Id> {
    ids: Vec<Id>,
    overflowed: bool,
}

impl<Id> Default for NoticeBatch<Id> {
    fn default() -> Self {
        Self {
            ids: Vec::new(),
            overflowed: false,
        }
    }
}

impl<Id: Eq> NoticeBatch<Id> {
    /// Builds a batch from already-deduplicated arrival-ordered ids and an `overflowed` flag.
    #[must_use]
    pub fn from_parts(ids: Vec<Id>, overflowed: bool) -> Self {
        Self { ids, overflowed }
    }

    /// Keeps `id` once; past the cap, only records that more arrived.
    pub fn add(&mut self, id: Id) {
        if self.ids.contains(&id) {
            return;
        }
        if self.ids.len() < MAX_BUSY_NOTICES {
            self.ids.push(id);
        } else {
            self.overflowed = true;
        }
    }

    /// `self` first, then `later`, deduplicated inside the cap.
    pub fn merge(mut self, later: Self) -> Self {
        self.overflowed |= later.overflowed;
        for id in later.ids {
            self.add(id);
        }
        self
    }

    /// Drops every id `settled` names; whether more arrived stays as it was.
    pub fn remove_settled(&mut self, settled: &Self) {
        self.ids.retain(|id| !settled.ids.contains(id));
    }

    /// Only name ids for which this submission owns the handover.
    pub fn retain_ids(&mut self, allow: impl FnMut(&Id) -> bool) {
        self.ids.retain(allow);
    }

    pub fn contains(&self, id: &Id) -> bool {
        self.ids.contains(id)
    }

    pub fn ids(&self) -> &[Id] {
        &self.ids
    }

    pub const fn overflowed(&self) -> bool {
        self.overflowed
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty() && !self.overflowed
    }
}

/// How one drain's batched prompt ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DrainSettlement {
    /// The run accepted the batched prompt.
    Accepted,
    /// The run was busy again before the prompt could start; it may be retried at the next
    /// idle boundary.
    BusyRace,
    /// The prompt was refused with no effect.
    Definite,
    /// Whether the prompt took effect is unknown.
    Uncertain,
    /// The run closed.
    Terminal,
}

/// What the run's watcher does after a drain settles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AfterDrain {
    /// More notices wait for this run: wait for its next idle boundary.
    WaitForIdle,
    /// Nothing waits for this run, or the run closed or was replaced.
    Done,
}

/// Whether retaining a notice started a queue that needs a watcher for its run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retained {
    StartedQueue,
    Joined,
    /// The session's queue already belongs to a later run: nothing was kept, and the later
    /// run's queue is untouched. The caller delivers to the current run instead.
    Stale,
}

struct SessionNotices<Run, Id> {
    run: Run,
    pending: NoticeBatch<Id>,
    draining: bool,
}

/// Every busy parent's queue on this Mac, keyed by local session.
pub struct BusyNotices<Key, Run, Id> {
    sessions: BTreeMap<Key, SessionNotices<Run, Id>>,
}

impl<Key, Run, Id> Default for BusyNotices<Key, Run, Id> {
    fn default() -> Self {
        Self {
            sessions: BTreeMap::new(),
        }
    }
}

impl<Key: Ord + Clone, Run: Ord + Copy, Id: Eq> BusyNotices<Key, Run, Id> {
    /// Keeps `id` for `run`. Runs are ordered: a queue kept for an earlier run of the session
    /// is dropped, with any batch it has out, and `run` starts its own; a notice resolved on
    /// an earlier run than the queue's own is refused as `Stale`, so a late arrival for a
    /// replaced run never erases the later run's acknowledged ids.
    pub fn retain(&mut self, key: &Key, run: Run, id: Id) -> Retained {
        let fresh = || SessionNotices {
            run,
            pending: NoticeBatch::default(),
            draining: false,
        };
        let (session, retained) = match self.sessions.get_mut(key) {
            Some(session) if session.run == run => (session, Retained::Joined),
            Some(session) if session.run > run => return Retained::Stale,
            Some(session) => {
                // The earlier run's queue never reaches this run.
                *session = fresh();
                (session, Retained::StartedQueue)
            }
            None => (
                self.sessions.entry(key.clone()).or_insert_with(fresh),
                Retained::StartedQueue,
            ),
        };
        session.pending.add(id);
        retained
    }

    /// Keeps a whole `batch` (preserving its `overflowed` flag) for `run`, placing `batch`
    /// ahead of any ids already pending on `run` while staying inside the 64-id cap. Returns
    /// `Stale` without touching a later run's queue.
    pub fn retain_batch(&mut self, key: &Key, run: Run, batch: NoticeBatch<Id>) -> Retained {
        if batch.is_empty() {
            return Retained::Joined;
        }
        let fresh = || SessionNotices {
            run,
            pending: NoticeBatch::default(),
            draining: false,
        };
        let (session, retained) = match self.sessions.get_mut(key) {
            Some(session) if session.run == run => (session, Retained::Joined),
            Some(session) if session.run > run => return Retained::Stale,
            Some(session) => {
                *session = fresh();
                (session, Retained::StartedQueue)
            }
            None => (
                self.sessions.entry(key.clone()).or_insert_with(fresh),
                Retained::StartedQueue,
            ),
        };
        let existing = std::mem::take(&mut session.pending);
        session.pending = batch.merge(existing);
        retained
    }

    pub fn has_later_run(&self, key: &Key, run: Run) -> bool {
        self.sessions
            .get(key)
            .is_some_and(|session| session.run > run)
    }

    pub fn holds(&self, key: &Key, run: Run, id: &Id) -> bool {
        self.sessions
            .get(key)
            .is_some_and(|entry| entry.run == run && entry.pending.ids.contains(id))
    }

    /// The whole pending batch for one prompt at `run`'s idle boundary; later notices start a
    /// fresh batch. `None` when nothing waits for that exact run, or a drain is already out.
    pub fn take(&mut self, key: &Key, run: Run) -> Option<NoticeBatch<Id>> {
        let session = self.sessions.get_mut(key)?;
        if session.run != run || session.draining || session.pending.is_empty() {
            return None;
        }
        session.draining = true;
        Some(std::mem::take(&mut session.pending))
    }

    /// Records how the drain of `batch`, taken for `run`, ended.
    pub fn settle(
        &mut self,
        key: &Key,
        run: Run,
        batch: NoticeBatch<Id>,
        settlement: DrainSettlement,
    ) -> AfterDrain {
        let Some(session) = self
            .sessions
            .get_mut(key)
            .filter(|session| session.run == run)
        else {
            // The run was replaced: its old batch is dropped and never touches the
            // replacement's queue.
            return AfterDrain::Done;
        };
        session.draining = false;
        match settlement {
            DrainSettlement::BusyRace => {
                let arrived = std::mem::take(&mut session.pending);
                session.pending = batch.merge(arrived);
            }
            // The run read every id the batch named: an arrival it already named is settled.
            DrainSettlement::Accepted => session.pending.remove_settled(&batch),
            DrainSettlement::Terminal => {
                // The run closed: nothing it kept can drain on it.
                self.sessions.remove(key);
                return AfterDrain::Done;
            }
            DrainSettlement::Definite | DrainSettlement::Uncertain => {}
        }
        if session.pending.is_empty() {
            self.sessions.remove(key);
            AfterDrain::Done
        } else {
            AfterDrain::WaitForIdle
        }
    }

    /// Drops `run`'s queue once that run is gone; a later run's queue stays. Returns any
    /// non-empty pending batch that was dropped so the caller can log it.
    pub fn discard(&mut self, key: &Key, run: Run) -> Option<NoticeBatch<Id>> {
        if self
            .sessions
            .get(key)
            .is_some_and(|session| session.run == run)
        {
            let dropped = self.sessions.remove(key)?.pending;
            if !dropped.is_empty() {
                return Some(dropped);
            }
        }
        None
    }

    /// The ids waiting for `run`, not counting a batch out for draining.
    #[cfg(test)]
    fn pending(&self, key: &Key, run: Run) -> Option<&NoticeBatch<Id>> {
        self.sessions
            .get(key)
            .filter(|session| session.run == run)
            .map(|session| &session.pending)
    }
}

#[cfg(test)]
#[path = "approval_notice_queue_test.rs"]
mod tests;
