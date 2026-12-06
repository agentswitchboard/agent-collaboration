#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The busy parent's approval-notice queue (`approvals/R53`, DEL-15 Flow A), as a pure state
//! machine with no I/O.
//!
//! While a parent's run is busy, notices for it are kept here: at most 64 distinct request ids
//! per run, with `overflowed` set once one more arrived. The queue is pinned to the exact run
//! (owner and generation) it was filled for. At the next idle boundary the whole batch is taken
//! for one prompt; notices that arrive meanwhile start a fresh batch for the same run. A busy
//! race hands the taken batch back and it merges with the fresh one inside the same cap. Any
//! other drain ending clears only the taken batch: Central still holds every request, pullable
//! with `approval_list` and re-offered on reconnect, so nothing is retried here. A batch taken
//! for a run that has since been replaced never touches the replacement's queue, and a notice
//! that arrives late for an earlier run than the queue's own is refused, never kept over it.
//! A queue forgotten because its run is gone hands back the ids it still kept, which were
//! already acknowledged, so the caller can keep them for the session's current run.
//!
//! Nothing here is durable: Central owns unread notice debt (`approvals/D40`).

use std::collections::BTreeMap;

/// The most distinct request ids one run's busy queue holds.
pub(crate) const MAX_BUSY_NOTICES: usize = 64;

/// One batch of distinct request ids, in arrival order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NoticeBatch<Id> {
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
    /// A batch of exactly one notice.
    pub(crate) fn single(id: Id) -> Self {
        let mut batch = Self::default();
        batch.add(id);
        batch
    }

    /// Keeps `id` once; past the cap, only records that more arrived.
    fn add(&mut self, id: Id) {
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
    fn merge(mut self, later: Self) -> Self {
        self.overflowed |= later.overflowed;
        for id in later.ids {
            self.add(id);
        }
        self
    }

    pub(crate) fn ids(&self) -> &[Id] {
        &self.ids
    }

    pub(crate) const fn overflowed(&self) -> bool {
        self.overflowed
    }

    fn is_empty(&self) -> bool {
        self.ids.is_empty() && !self.overflowed
    }
}

/// How one drain's batched prompt ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DrainSettlement {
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
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum AfterDrain<Id> {
    /// More notices wait for this run: wait for its next idle boundary.
    WaitForIdle,
    /// Nothing waits for this run.
    Done,
    /// The run closed or was replaced and these acknowledged ids never reached a prompt:
    /// the watcher keeps them for the session's current run.
    Orphaned(NoticeBatch<Id>),
}

/// Whether retaining a notice started a queue that needs a watcher for its run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Retained {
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
pub(crate) struct BusyNotices<Key, Run, Id> {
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
    /// is discarded first, and a notice resolved on an earlier run than the queue's own is
    /// refused as `Stale`, so a late arrival for a replaced run never erases the later run's
    /// acknowledged ids.
    #[cfg(test)]
    pub(crate) fn retain(&mut self, key: &Key, run: Run, id: Id) -> Retained {
        self.retain_batch(key, run, NoticeBatch::single(id))
    }

    /// Keeps every id of `batch` (and its overflow) for `run`, as `retain` keeps one: how a
    /// replaced run's kept ids move onto the session's current run.
    pub(crate) fn retain_batch(&mut self, key: &Key, run: Run, batch: NoticeBatch<Id>) -> Retained {
        let fresh = || SessionNotices {
            run,
            pending: NoticeBatch::default(),
            draining: false,
        };
        let (session, retained) = match self.sessions.get_mut(key) {
            Some(session) if session.run == run => (session, Retained::Joined),
            Some(session) if session.run > run => return Retained::Stale,
            Some(session) => {
                // The earlier run's kept ids were acknowledged: they move to this run. A batch
                // that run has out comes back through its own settlement.
                let kept = std::mem::take(&mut session.pending);
                *session = fresh();
                session.pending = kept;
                (session, Retained::StartedQueue)
            }
            None => (
                self.sessions.entry(key.clone()).or_insert_with(fresh),
                Retained::StartedQueue,
            ),
        };
        session.pending = std::mem::take(&mut session.pending).merge(batch);
        retained
    }

    /// The whole pending batch for one prompt at `run`'s idle boundary; later notices start a
    /// fresh batch. `None` when nothing waits for that exact run, or a drain is already out.
    pub(crate) fn take(&mut self, key: &Key, run: Run) -> Option<NoticeBatch<Id>> {
        let session = self.sessions.get_mut(key)?;
        if session.run != run || session.draining || session.pending.is_empty() {
            return None;
        }
        session.draining = true;
        Some(std::mem::take(&mut session.pending))
    }

    /// Records how the drain of `batch`, taken for `run`, ended.
    pub(crate) fn settle(
        &mut self,
        key: &Key,
        run: Run,
        batch: NoticeBatch<Id>,
        settlement: DrainSettlement,
    ) -> AfterDrain<Id> {
        let not_prompted = match settlement {
            DrainSettlement::BusyRace | DrainSettlement::Definite | DrainSettlement::Terminal => {
                Some(batch)
            }
            DrainSettlement::Accepted | DrainSettlement::Uncertain => None,
        };
        let Some(session) = self
            .sessions
            .get_mut(key)
            .filter(|session| session.run == run)
        else {
            // The run was replaced: its old batch never touches the replacement's queue. One
            // that had no effect goes back to the watcher, to be kept for the current run.
            return not_prompted.map_or(AfterDrain::Done, AfterDrain::Orphaned);
        };
        session.draining = false;
        match (settlement, not_prompted) {
            (DrainSettlement::BusyRace, Some(batch)) => {
                let arrived = std::mem::take(&mut session.pending);
                session.pending = batch.merge(arrived);
            }
            (DrainSettlement::Terminal, Some(batch)) => {
                // The run closed: nothing it kept can drain on it.
                let arrived = std::mem::take(&mut session.pending);
                self.sessions.remove(key);
                return AfterDrain::Orphaned(batch.merge(arrived));
            }
            (
                DrainSettlement::Accepted
                | DrainSettlement::Definite
                | DrainSettlement::Uncertain
                | DrainSettlement::BusyRace
                | DrainSettlement::Terminal,
                _,
            ) => {}
        }
        if session.pending.is_empty() {
            self.sessions.remove(key);
            AfterDrain::Done
        } else {
            AfterDrain::WaitForIdle
        }
    }

    /// Forgets `run`'s queue once that run is gone and answers the ids it still kept, which
    /// were already acknowledged: the caller moves them onto the session's current run. A
    /// newer run's queue stays, and `None` is answered for it.
    pub(crate) fn discard(&mut self, key: &Key, run: Run) -> Option<NoticeBatch<Id>> {
        if self
            .sessions
            .get(key)
            .is_some_and(|session| session.run == run)
        {
            return self
                .sessions
                .remove(key)
                .map(|session| session.pending)
                .filter(|pending| !pending.is_empty());
        }
        None
    }

    /// The ids waiting for `run`, not counting a batch out for draining.
    #[cfg(test)]
    pub(crate) fn pending(&self, key: &Key, run: Run) -> Option<&NoticeBatch<Id>> {
        self.sessions
            .get(key)
            .filter(|session| session.run == run)
            .map(|session| &session.pending)
    }
}

#[cfg(test)]
#[path = "approval_notice_queue_test.rs"]
mod tests;
