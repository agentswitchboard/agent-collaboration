#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! `approvals/R53` and V15's queue cases, against an oracle restated from the program design:
//! duplicates coalesce, the first 64 distinct ids stay with `overflowed` once one more came,
//! a busy race merges the taken batch with fresh arrivals into one deduplicated cap-64 batch
//! (`overflowed = taken || arrived || unique > 64`), every other drain ending clears only the
//! taken batch, and an older run's batch never reaches or discards a replacement run's queue.

use hegel::generators as gs;

use super::{AfterDrain, BusyNotices, DrainSettlement, MAX_BUSY_NOTICES, NoticeBatch, Retained};

const PARENT: &str = "parent";
const FIRST_RUN: u8 = 1;
const REPLACEMENT_RUN: u8 = 2;

#[test]
fn a_hundred_and_five_busy_notices_keep_the_first_sixty_four_and_say_more_came() {
    // Arrange
    let mut notices = BusyNotices::<&str, u8, u32>::default();

    // Act: 105 distinct ids, each sent twice.
    let mut started = 0;
    for id in 1..=105 {
        for _ in 0..2 {
            if notices.retain(&PARENT, FIRST_RUN, id) == Retained::StartedQueue {
                started += 1;
            }
        }
    }
    let batch = notices.take(&PARENT, FIRST_RUN).unwrap();

    // Assert
    assert_eq!(started, 1, "one watcher per run");
    assert_eq!(batch.ids(), (1..=64).collect::<Vec<_>>());
    assert!(batch.overflowed());
    assert_eq!(
        notices.settle(&PARENT, FIRST_RUN, batch, DrainSettlement::Accepted),
        AfterDrain::Done
    );
    assert!(notices.take(&PARENT, FIRST_RUN).is_none());
}

#[test]
fn a_busy_race_merges_the_full_snapshot_with_fresh_arrivals_inside_the_cap() {
    // Arrange: a full 64-id batch is out for draining.
    let mut notices = BusyNotices::<&str, u8, u32>::default();
    for id in 1..=64 {
        let _ = notices.retain(&PARENT, FIRST_RUN, id);
    }
    let taken = notices.take(&PARENT, FIRST_RUN).unwrap();
    assert!(!taken.overflowed());
    // Fresh arrivals during the drain, one a duplicate of the taken batch.
    for id in [3, 65, 66] {
        assert_eq!(
            notices.retain(&PARENT, FIRST_RUN, id),
            Retained::Joined,
            "a draining run keeps its watcher"
        );
    }

    // Act
    let after = notices.settle(&PARENT, FIRST_RUN, taken, DrainSettlement::BusyRace);

    // Assert: 66 unique ids; the first 64 stay and the batch says more came.
    assert_eq!(after, AfterDrain::WaitForIdle);
    let merged = notices.pending(&PARENT, FIRST_RUN).unwrap();
    assert_eq!(merged.ids(), (1..=64).collect::<Vec<_>>());
    assert!(merged.overflowed());
}

#[test]
fn every_other_drain_ending_clears_only_the_taken_batch_without_retrying_it() {
    for settlement in [
        DrainSettlement::Definite,
        DrainSettlement::Uncertain,
        DrainSettlement::Terminal,
        DrainSettlement::Accepted,
    ] {
        // Arrange
        let mut notices = BusyNotices::<&str, u8, u32>::default();
        let _ = notices.retain(&PARENT, FIRST_RUN, 1);
        let taken = notices.take(&PARENT, FIRST_RUN).unwrap();
        let _ = notices.retain(&PARENT, FIRST_RUN, 2);

        // Act
        let after = notices.settle(&PARENT, FIRST_RUN, taken, settlement);

        // Assert: id 1 is gone (Central keeps it pullable); id 2 still waits.
        assert_eq!(after, AfterDrain::WaitForIdle, "{settlement:?}");
        assert_eq!(notices.pending(&PARENT, FIRST_RUN).unwrap().ids(), [2]);
    }
}

#[test]
fn an_older_runs_batch_never_reaches_or_discards_the_replacement_runs_queue() {
    // Arrange: the first run's batch is out; the run is replaced and a notice arrives for it.
    let mut notices = BusyNotices::<&str, u8, u32>::default();
    let _ = notices.retain(&PARENT, FIRST_RUN, 1);
    let stale = notices.take(&PARENT, FIRST_RUN).unwrap();
    assert_eq!(
        notices.retain(&PARENT, REPLACEMENT_RUN, 9),
        Retained::StartedQueue
    );

    // Act: the old drain settles as a busy race, then the old run is discarded.
    let after = notices.settle(&PARENT, FIRST_RUN, stale, DrainSettlement::BusyRace);
    notices.discard(&PARENT, FIRST_RUN);

    // Assert
    assert_eq!(after, AfterDrain::Done);
    assert!(notices.take(&PARENT, FIRST_RUN).is_none());
    let replacement = notices.take(&PARENT, REPLACEMENT_RUN).unwrap();
    assert_eq!(replacement.ids(), [9]);
}

/// The oracle: one session's queue as the program design states it.
#[derive(Clone, Default)]
struct Oracle {
    run: Option<u8>,
    pending: Vec<u32>,
    overflowed: bool,
    out: Option<(u8, Vec<u32>, bool)>,
}

impl Oracle {
    fn add(ids: &mut Vec<u32>, overflowed: &mut bool, id: u32) {
        if ids.contains(&id) {
            return;
        }
        if ids.len() < MAX_BUSY_NOTICES {
            ids.push(id);
        } else {
            *overflowed = true;
        }
    }

    /// A notice for another run starts that run's queue; a batch still out for the replaced
    /// run can no longer land anywhere.
    fn retain(&mut self, run: u8, id: u32) {
        if self.run != Some(run) {
            self.run = Some(run);
            self.pending.clear();
            self.overflowed = false;
        }
        Self::add(&mut self.pending, &mut self.overflowed, id);
    }

    fn take(&mut self, run: u8) -> bool {
        let draining = self.out.as_ref().is_some_and(|(out_run, ..)| Some(*out_run) == self.run);
        if self.run != Some(run) || draining || (self.pending.is_empty() && !self.overflowed) {
            return false;
        }
        self.out = Some((run, std::mem::take(&mut self.pending), self.overflowed));
        self.overflowed = false;
        true
    }

    fn settle(&mut self, busy_race: bool) {
        let Some((run, ids, overflowed)) = self.out.take() else {
            return;
        };
        if self.run != Some(run) {
            return;
        }
        if busy_race {
            let mut merged = ids;
            let mut flag = overflowed || self.overflowed;
            for id in std::mem::take(&mut self.pending) {
                Self::add(&mut merged, &mut flag, id);
            }
            self.pending = merged;
            self.overflowed = flag;
        }
        if self.pending.is_empty() && !self.overflowed {
            self.run = None;
        }
    }
}

#[hegel::test(test_cases = 400)]
fn every_history_matches_the_queue_oracle(case: hegel::TestCase) {
    // Arrange
    let mut notices = BusyNotices::<&str, u8, u32>::default();
    let mut oracle = Oracle::default();
    let mut out: Option<(u8, NoticeBatch<u32>)> = None;
    let steps = case.draw(gs::integers::<usize>().min_value(1).max_value(200));
    // A run's (owner, generation) never comes back once replaced, so runs only move forward.
    let mut replaced = false;

    for _ in 0..steps {
        replaced |= case.draw(gs::integers::<u8>().min_value(0).max_value(9)) == 0;
        let run = if replaced { REPLACEMENT_RUN } else { FIRST_RUN };
        // Act / Assert
        match case.draw(gs::integers::<u8>().min_value(0).max_value(4)) {
            0..=2 => {
                let id = case.draw(gs::integers::<u32>().min_value(1).max_value(90));
                let _ = notices.retain(&PARENT, run, id);
                oracle.retain(run, id);
            }
            3 => {
                let taken = notices.take(&PARENT, run);
                assert_eq!(taken.is_some(), oracle.take(run));
                if let Some(batch) = taken {
                    let (_, ids, flag) = oracle.out.clone().unwrap();
                    assert_eq!(batch.ids(), ids.as_slice());
                    assert_eq!(batch.overflowed(), flag);
                    out = Some((run, batch));
                }
            }
            _ => {
                if let Some((taken_run, batch)) = out.take() {
                    let busy_race = case.draw(gs::booleans());
                    let settlement = if busy_race {
                        DrainSettlement::BusyRace
                    } else {
                        DrainSettlement::Uncertain
                    };
                    let _ = notices.settle(&PARENT, taken_run, batch, settlement);
                    oracle.settle(busy_race);
                }
            }
        }
        for check_run in [FIRST_RUN, REPLACEMENT_RUN] {
            let actual = notices.pending(&PARENT, check_run);
            if oracle.run == Some(check_run) {
                let pending = actual.unwrap();
                assert_eq!(pending.ids(), oracle.pending.as_slice());
                assert_eq!(pending.overflowed(), oracle.overflowed);
                assert!(pending.ids().len() <= MAX_BUSY_NOTICES);
            } else if let Some(pending) = actual {
                assert!(
                    pending.ids().is_empty() && !pending.overflowed(),
                    "run {check_run} kept ids the oracle dropped"
                );
            }
        }
    }
}
