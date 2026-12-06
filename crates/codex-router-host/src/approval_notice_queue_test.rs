#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! `approvals/R53` and V15's queue cases, against an oracle restated from the program design:
//! duplicates coalesce, the first 64 distinct ids stay with `overflowed` once one more came,
//! a busy race merges the taken batch with fresh arrivals into one deduplicated cap-64 batch
//! (`overflowed = taken || arrived || unique > 64`), every other drain ending clears only the
//! taken batch, an older run's batch never reaches or discards a replacement run's queue, and
//! a notice resolved on an older run that lands after a later run kept ids is refused without
//! touching them. An acknowledged id is never dropped unprompted: a later run's queue keeps
//! what the replaced run kept, and a replaced or closed run's unprompted batch comes back to
//! be kept for the live run. The property history delivers stale arrivals out of order.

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
fn a_run_that_closes_under_its_drain_hands_back_every_id_it_kept() {
    // Arrange: id 1 is out for draining and id 2 arrived meanwhile; both were acknowledged.
    let mut notices = BusyNotices::<&str, u8, u32>::default();
    let _ = notices.retain(&PARENT, FIRST_RUN, 1);
    let taken = notices.take(&PARENT, FIRST_RUN).unwrap();
    let _ = notices.retain(&PARENT, FIRST_RUN, 2);

    // Act
    let after = notices.settle(&PARENT, FIRST_RUN, taken, DrainSettlement::Terminal);

    // Assert: the queue is gone and both ids come back to be kept for the current run.
    let AfterDrain::Orphaned(orphaned) = after else {
        panic!("{after:?}");
    };
    assert_eq!(orphaned.ids(), [1, 2]);
    assert!(notices.pending(&PARENT, FIRST_RUN).is_none());
}

#[test]
fn an_older_runs_batch_never_reaches_the_replacement_queue_and_comes_back_unprompted() {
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
    let discarded = notices.discard(&PARENT, FIRST_RUN);

    // Assert: the replacement's queue is untouched, and the unprompted batch comes back.
    assert_eq!(after, AfterDrain::Orphaned(NoticeBatch::single(1)));
    assert_eq!(discarded, None);
    assert!(notices.take(&PARENT, FIRST_RUN).is_none());
    let replacement = notices.take(&PARENT, REPLACEMENT_RUN).unwrap();
    assert_eq!(replacement.ids(), [9]);
}

#[test]
fn a_later_runs_queue_keeps_what_the_replaced_run_had_acknowledged() {
    // Arrange: the first run acknowledged 1 and 2; the owner replaced it before it drained.
    let mut notices = BusyNotices::<&str, u8, u32>::default();
    let _ = notices.retain(&PARENT, FIRST_RUN, 1);
    let _ = notices.retain(&PARENT, FIRST_RUN, 2);

    // Act
    let started = notices.retain(&PARENT, REPLACEMENT_RUN, 9);

    // Assert
    assert_eq!(started, Retained::StartedQueue);
    assert_eq!(
        notices.take(&PARENT, REPLACEMENT_RUN).unwrap().ids(),
        [1, 2, 9]
    );
}

#[test]
fn a_gone_runs_discard_answers_its_kept_ids_and_a_replacement_keeps_them_once() {
    // Arrange: the first run kept 1 and 2, the replacement already kept 2 and 3.
    let mut gone = BusyNotices::<&str, u8, u32>::default();
    let _ = gone.retain(&PARENT, FIRST_RUN, 1);
    let _ = gone.retain(&PARENT, FIRST_RUN, 2);
    let mut notices = BusyNotices::<&str, u8, u32>::default();
    let _ = notices.retain(&PARENT, REPLACEMENT_RUN, 2);
    let _ = notices.retain(&PARENT, REPLACEMENT_RUN, 3);

    // Act
    let kept = gone.discard(&PARENT, FIRST_RUN).unwrap();
    let joined = notices.retain_batch(&PARENT, REPLACEMENT_RUN, kept);

    // Assert: each id waits once, in arrival order; the gone run keeps nothing.
    assert_eq!(joined, Retained::Joined);
    assert_eq!(
        notices.take(&PARENT, REPLACEMENT_RUN).unwrap().ids(),
        [2, 3, 1]
    );
    assert_eq!(gone.discard(&PARENT, FIRST_RUN), None);
}

#[test]
fn a_late_notice_for_a_replaced_run_never_erases_the_replacements_acknowledged_ids() {
    // Arrange: the replacement run acknowledged 90 while a notice for the first run was still
    // being delivered.
    let mut notices = BusyNotices::<&str, u8, u32>::default();
    assert_eq!(
        notices.retain(&PARENT, REPLACEMENT_RUN, 90),
        Retained::StartedQueue
    );

    // Act: the first run's delivery lands late.
    let stale = notices.retain(&PARENT, FIRST_RUN, 11);

    // Assert: refused, and the replacement still drains exactly its own id, once.
    assert_eq!(stale, Retained::Stale);
    assert!(notices.take(&PARENT, FIRST_RUN).is_none());
    let batch = notices.take(&PARENT, REPLACEMENT_RUN).unwrap();
    assert_eq!(batch.ids(), [90]);
    assert!(!batch.overflowed());
    assert_eq!(
        notices.settle(&PARENT, REPLACEMENT_RUN, batch, DrainSettlement::Accepted),
        AfterDrain::Done
    );
    assert!(notices.take(&PARENT, REPLACEMENT_RUN).is_none());
}

#[test]
fn a_late_notice_during_the_replacements_drain_is_refused_and_the_drain_settles_whole() {
    // Arrange: the replacement's batch is out for draining.
    let mut notices = BusyNotices::<&str, u8, u32>::default();
    let _ = notices.retain(&PARENT, REPLACEMENT_RUN, 90);
    let taken = notices.take(&PARENT, REPLACEMENT_RUN).unwrap();

    // Act
    let stale = notices.retain(&PARENT, FIRST_RUN, 11);
    let after = notices.settle(&PARENT, REPLACEMENT_RUN, taken, DrainSettlement::BusyRace);

    // Assert: the busy race hands back exactly the replacement's own id.
    assert_eq!(stale, Retained::Stale);
    assert_eq!(after, AfterDrain::WaitForIdle);
    assert_eq!(
        notices.pending(&PARENT, REPLACEMENT_RUN).unwrap().ids(),
        [90]
    );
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

    /// A notice for a later run starts that run's queue, which keeps every id the replaced run
    /// had acknowledged (a batch still out for the replaced run comes back through its
    /// settlement); a notice for an earlier run than the queue's own is refused and changes
    /// nothing.
    fn retain(&mut self, run: u8, id: u32) -> bool {
        self.retain_batch(run, &[id], false)
    }

    fn retain_batch(&mut self, run: u8, ids: &[u32], overflowed: bool) -> bool {
        match self.run {
            Some(current) if run < current => return false,
            Some(_) | None => self.run = Some(run),
        }
        self.overflowed |= overflowed;
        for id in ids {
            Self::add(&mut self.pending, &mut self.overflowed, *id);
        }
        true
    }

    fn take(&mut self, run: u8) -> bool {
        let draining = self
            .out
            .as_ref()
            .is_some_and(|(out_run, ..)| Some(*out_run) == self.run);
        if self.run != Some(run) || draining || (self.pending.is_empty() && !self.overflowed) {
            return false;
        }
        self.out = Some((run, std::mem::take(&mut self.pending), self.overflowed));
        self.overflowed = false;
        true
    }

    /// Settles the batch out; a busy race on a replaced run answers that batch, unprompted.
    fn settle(&mut self, busy_race: bool) -> Option<(Vec<u32>, bool)> {
        let (run, ids, overflowed) = self.out.take()?;
        if self.run != Some(run) {
            return busy_race.then_some((ids, overflowed));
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
        None
    }
}

/// The runs the generator uses: the session's run moves forward through these, and a
/// concurrent delivery resolved on an earlier one may still land after a later one.
const RUNS: [u8; 3] = [1, 2, 3];

#[hegel::test(test_cases = 400)]
fn every_history_matches_the_queue_oracle(case: hegel::TestCase) {
    // Arrange
    let mut notices = BusyNotices::<&str, u8, u32>::default();
    let mut oracle = Oracle::default();
    let mut out: Option<(u8, NoticeBatch<u32>)> = None;
    let steps = case.draw(gs::integers::<usize>().min_value(1).max_value(200));
    // The session's live run only moves forward; the watcher drains only the live run.
    let mut live = 0_usize;

    for _ in 0..steps {
        if live + 1 < RUNS.len() && case.draw(gs::integers::<u8>().min_value(0).max_value(9)) == 0 {
            live += 1;
        }
        let run = RUNS[live];
        // Act / Assert
        match case.draw(gs::integers::<u8>().min_value(0).max_value(5)) {
            0..=2 => {
                let id = case.draw(gs::integers::<u32>().min_value(1).max_value(90));
                let _ = notices.retain(&PARENT, run, id);
                assert!(oracle.retain(run, id));
            }
            5 => {
                // A delivery resolved on any run up to the live one, landing now: possibly
                // after a later run already kept ids.
                let resolved_on =
                    RUNS[case.draw(gs::integers::<usize>().min_value(0).max_value(live))];
                let id = case.draw(gs::integers::<u32>().min_value(91).max_value(120));
                let before = notices.pending(&PARENT, run).cloned();
                let retained = notices.retain(&PARENT, resolved_on, id);
                let kept = oracle.retain(resolved_on, id);
                assert_eq!(retained != Retained::Stale, kept);
                if retained == Retained::Stale {
                    assert_eq!(
                        notices.pending(&PARENT, run).cloned(),
                        before,
                        "a stale arrival changed the live run's queue"
                    );
                }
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
                    let after = notices.settle(&PARENT, taken_run, batch, settlement);
                    let orphaned = oracle.settle(busy_race);
                    // The watcher keeps an unprompted batch of a replaced run for the live run.
                    match (after, orphaned) {
                        (AfterDrain::Orphaned(batch), Some((ids, flag))) => {
                            assert_eq!(batch.ids(), ids.as_slice());
                            assert_eq!(batch.overflowed(), flag);
                            let _ = notices.retain_batch(&PARENT, run, batch);
                            assert!(oracle.retain_batch(run, &ids, flag));
                        }
                        (AfterDrain::Done | AfterDrain::WaitForIdle, None) => {}
                        (after, orphaned) => panic!("{after:?} against {orphaned:?}"),
                    }
                }
            }
        }
        for check_run in RUNS {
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
