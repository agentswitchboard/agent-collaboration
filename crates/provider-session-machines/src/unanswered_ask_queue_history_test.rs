//! Generated-history harness for `unanswered_ask_queue_test.rs`.
//!
//! Draws both cold-start random histories and targeted opening situations for the rare
//! multi-step conditions (busy when idle, list overflow, release while a try is in flight,
//! and unreported open ask), then continues each history at random while enforcing all
//! waiting, deduplication, and delivery invariants.

use std::collections::BTreeSet;

use hegel::generators as gs;

use super::{
    AttemptEnding, FIRST_RUN, MAX_LISTED_NOTES, MessagePlacement, NoteKept, Notes, RunView,
    SESSION, UnansweredAskBatch, WatcherStep, turn,
};

/// What the generated histories must have reached for their invariants to mean
/// something.
#[derive(Debug, Default)]
pub(super) struct Reached {
    pub(super) refused_by_an_unreported_ask: usize,
    pub(super) late_count: usize,
    pub(super) replaced_with_notes: usize,
    pub(super) ended_with_notes: usize,
    pub(super) held_back: usize,
    pub(super) held_when_tried: usize,
    pub(super) released_during_the_try: usize,
    pub(super) busy_when_idle: usize,
    pub(super) into_turn: usize,
    pub(super) new_turn: usize,
    pub(super) counted_past_the_list: usize,
}

/// The agent with its harness, stated without the policy.
struct Agent {
    run: u8,
    open: BTreeSet<u32>,
    turn: Option<u128>,
    last_ended: Option<u128>,
    /// No cancel, setting change or queued prompt is in the way.
    takes_message: bool,
    /// An earlier send holds the session, which its view doesn't show.
    held: bool,
    next_ask: u32,
    next_turn: u128,
    order: u64,
    /// Counts taken but not yet delivered: `(run, open, order)`.
    counts: Vec<(u8, usize, u64)>,
    newest_delivered: u64,
}

impl Agent {
    fn count(&mut self) {
        self.order += 1;
        self.counts.push((self.run, self.open.len(), self.order));
    }

    fn view(&self) -> RunView {
        RunView {
            turn: self.turn.map(turn),
            last_ended: self.last_ended.map(turn),
            takes_message: self.takes_message,
        }
    }
}

struct Attempted {
    run: u8,
    batch: UnansweredAskBatch<u32>,
    taken: bool,
    ending: AttemptEnding,
}

struct History {
    notes: Notes,
    agent: Agent,
    /// Asks of the live run that ended without an answer, and how many sent messages accounted for.
    ended: BTreeSet<u32>,
    told: BTreeSet<u32>,
    told_count: usize,
    out: Option<Attempted>,
    /// Why the last attempt was refused, until something ends that cause.
    refused_for: Option<AttemptEnding>,
}

impl History {
    fn new() -> Self {
        Self {
            notes: Notes::default(),
            agent: Agent {
                run: FIRST_RUN,
                open: BTreeSet::new(),
                turn: Some(1),
                last_ended: None,
                takes_message: true,
                held: false,
                next_ask: 0,
                next_turn: 2,
                order: 0,
                counts: Vec::new(),
                newest_delivered: 0,
            },
            ended: BTreeSet::new(),
            told: BTreeSet::new(),
            told_count: 0,
            out: None,
            refused_for: None,
        }
    }

    fn open_asks(&mut self, count: usize) {
        for _ in 0..count {
            self.agent.open.insert(self.agent.next_ask);
            self.agent.next_ask += 1;
            self.agent.count();
        }
    }

    fn end_asks(&mut self, count: usize, refused_by_a_person: bool) {
        for _ in 0..count {
            let Some(id) = self.agent.open.pop_first() else {
                break;
            };
            self.agent.count();
            if !refused_by_a_person {
                self.ended.insert(id);
                assert_ne!(
                    self.notes.ask_ended(&SESSION, self.agent.run, id),
                    NoteKept::Stale
                );
            }
        }
    }

    fn settle_out(&mut self) {
        if let Some(attempt) = self.out.take() {
            if attempt.run == self.agent.run && attempt.taken {
                self.told_count += attempt.batch.listed().len() + attempt.batch.more();
            }
            self.notes
                .settle(&SESSION, attempt.run, attempt.batch, attempt.ending);
        }
    }

    fn release(&mut self) {
        self.notes.hold_released(&SESSION, self.agent.run);
        if self.refused_for == Some(AttemptEnding::HeldByEarlierSend) {
            self.refused_for = None;
        }
    }

    fn run_changed(&mut self) {
        self.notes.run_changed(&SESSION, self.agent.run);
        if self.refused_for == Some(AttemptEnding::RunBusy) {
            self.refused_for = None;
        }
    }

    fn deliver_count(&mut self, at: usize, reached: &mut Reached) {
        let (run, open, order) = self.agent.counts.remove(at);
        if order < self.agent.newest_delivered {
            reached.late_count += 1;
        } else {
            self.agent.newest_delivered = order;
            if open == 0 && run == self.agent.run {
                self.refused_for = None;
            }
        }
        self.notes.open_asks(&SESSION, run, open, order);
    }

    fn attempt(
        &mut self,
        case: &hegel::TestCase,
        forced_ending: Option<AttemptEnding>,
        reached: &mut Reached,
    ) -> Option<Attempted> {
        let WatcherStep::Send { batch, placement } =
            self.notes
                .next_step(&SESSION, self.agent.run, self.agent.view())
        else {
            if !self.agent.takes_message && self.ended.len() > self.told.len() {
                reached.held_back += 1;
            }
            return None;
        };
        assert!(
            self.agent.takes_message,
            "sent while the run takes no message"
        );
        assert_eq!(self.refused_for, None, "retried with nothing changed");
        assert!(batch.listed().len() <= MAX_LISTED_NOTES);
        assert!(
            batch.listed().iter().all(|id| self.ended.contains(id)),
            "an ask of another run, or one not answered yet"
        );
        match placement {
            MessagePlacement::IntoTurn(_) => reached.into_turn += 1,
            MessagePlacement::NewTurn => reached.new_turn += 1,
        }
        if batch.more() > 0 {
            reached.counted_past_the_list += 1;
        }
        // The session is held or busy, or the agent refuses: while an ask is open,
        // whatever was reported of it, and sometimes for its own reasons.
        let ending = if self.agent.held {
            reached.held_when_tried += 1;
            AttemptEnding::HeldByEarlierSend
        } else if !self.agent.open.is_empty() {
            reached.refused_by_an_unreported_ask += 1;
            AttemptEnding::NotTaken
        } else if let Some(ending) = forced_ending {
            ending
        } else {
            match case.draw(gs::integers::<u8>().max_value(7)) {
                0 => AttemptEnding::NotTaken,
                1 => AttemptEnding::RunBusy,
                _ => AttemptEnding::PerhapsTaken,
            }
        };
        self.refused_for = match ending {
            AttemptEnding::PerhapsTaken => {
                for id in batch.listed() {
                    assert!(self.told.insert(*id), "ask {id} told twice");
                }
                None
            }
            // Inside a turn only its end counts.
            AttemptEnding::RunBusy if self.agent.turn.is_some() => Some(AttemptEnding::NotTaken),
            AttemptEnding::RunBusy => {
                reached.busy_when_idle += 1;
                Some(AttemptEnding::RunBusy)
            }
            AttemptEnding::HeldByEarlierSend | AttemptEnding::NotTaken => Some(ending),
        };
        Some(Attempted {
            run: self.agent.run,
            batch,
            taken: ending == AttemptEnding::PerhapsTaken,
            ending,
        })
    }

    /// Four tenths of histories draw one of the rare opening situations before continuing at
    /// random; the rest start cold in turn 1.
    fn draw_opening(&mut self, case: &hegel::TestCase, reached: &mut Reached) {
        match case.draw(gs::integers::<u8>().max_value(9)) {
            0 => {
                // Idle run with an ended ask whose attempt meets a run that has just become busy.
                self.agent.turn = None;
                self.agent.last_ended = Some(1);
                self.open_asks(1);
                self.end_asks(1, false);
                self.deliver_count(self.agent.counts.len() - 1, reached);
                self.out = self.attempt(case, Some(AttemptEnding::RunBusy), reached);
            }
            1 => {
                // More ended asks than fit in one listed batch before the first send.
                let count = case.draw(
                    gs::integers::<usize>()
                        .min_value(MAX_LISTED_NOTES + 1)
                        .max_value(MAX_LISTED_NOTES + 3),
                );
                self.open_asks(count);
                self.end_asks(count, false);
                self.deliver_count(self.agent.counts.len() - 1, reached);
                self.out = self.attempt(case, None, reached);
            }
            2 => {
                // Held when tried, then released while that attempt is still in flight.
                self.agent.held = true;
                self.open_asks(1);
                self.end_asks(1, false);
                self.deliver_count(self.agent.counts.len() - 1, reached);
                self.out = self.attempt(case, None, reached);
                self.agent.held = false;
                if self.out.is_some() {
                    reached.released_during_the_try += 1;
                }
                self.release();
            }
            3 => {
                // One ask ended while another is still open and unreported to the watcher.
                self.open_asks(2);
                self.end_asks(1, false);
                self.out = self.attempt(case, None, reached);
            }
            _ => {}
        }
    }
}

pub(super) fn history(case: &hegel::TestCase, reached: &mut Reached) {
    // Arrange
    let mut h = History::new();
    h.draw_opening(case, reached);
    let steps = case.draw(gs::integers::<usize>().min_value(1).max_value(120));

    // Act
    for _ in 0..steps {
        match case.draw(gs::integers::<u8>().max_value(13)) {
            0 | 1 => h.open_asks(if case.draw(gs::booleans()) { 1 } else { 5 }),
            2 | 3 => {
                let refused_by_a_person = case.draw(gs::booleans());
                h.end_asks(
                    if case.draw(gs::booleans()) { 1 } else { 5 },
                    refused_by_a_person,
                );
            }
            4 | 5 if !h.agent.counts.is_empty() => {
                let at = case.draw(
                    gs::integers::<usize>().max_value(h.agent.counts.len().saturating_sub(1)),
                );
                h.deliver_count(at, reached);
            }
            4 | 5 => {}
            6 => {
                if let Some(turn) = h.agent.turn.take() {
                    h.agent.last_ended = Some(turn);
                    h.refused_for = None;
                } else {
                    h.agent.turn = Some(h.agent.next_turn);
                    h.agent.next_turn += 1;
                }
            }
            7 if case.draw(gs::integers::<u8>().max_value(9)) == 0 => {
                // The run is closed, as its watcher sees it, or replaced under it.
                let closed = case.draw(gs::booleans());
                if h.ended.len() > h.told_count {
                    if closed {
                        reached.ended_with_notes += 1;
                    } else {
                        reached.replaced_with_notes += 1;
                    }
                }
                if closed {
                    h.notes.discard(&SESSION, h.agent.run);
                    assert_eq!(
                        h.notes.next_step(&SESSION, h.agent.run, h.agent.view()),
                        WatcherStep::Stop
                    );
                }
                h.agent.run += 1;
                h.agent.open.clear();
                h.agent.turn = None;
                h.agent.last_ended = None;
                h.agent.held = false;
                if !closed {
                    h.agent.count();
                }
                h.ended.clear();
                h.told.clear();
                h.told_count = 0;
                h.refused_for = None;
            }
            7 => {}
            8 => h.agent.takes_message = !h.agent.takes_message,
            9 if !h.agent.held => h.agent.held = true,
            9 => {
                h.agent.held = false;
                if h.out.is_some() {
                    reached.released_during_the_try += 1;
                }
                h.release();
            }
            // Another session's send is over: it may only cost a try.
            10 => h.release(),
            11 => h.run_changed(),
            _ if h.out.is_some() => h.settle_out(),
            _ => h.out = h.attempt(case, None, reached),
        }
    }

    // Assert: once the run is ready, everything that ended without an answer was
    // told, and nothing twice.
    h.settle_out();
    h.agent.takes_message = true;
    if !h.agent.open.is_empty() {
        h.agent.open.clear();
        h.agent.count();
    }
    while !h.agent.counts.is_empty() {
        h.deliver_count(0, reached);
    }
    // Only the end of the refusal's own cause: nothing else comes to an idle run.
    match h.refused_for {
        None | Some(AttemptEnding::PerhapsTaken) => {}
        Some(AttemptEnding::HeldByEarlierSend) => h.release(),
        Some(AttemptEnding::RunBusy) => h.run_changed(),
        Some(AttemptEnding::NotTaken) => {
            h.agent.last_ended = h.agent.turn.take().or(Some(h.agent.next_turn));
        }
    }
    if let WatcherStep::Send { batch, .. } =
        h.notes.next_step(&SESSION, h.agent.run, h.agent.view())
    {
        for id in batch.listed() {
            assert!(h.told.insert(*id), "ask {id} told twice");
        }
        h.told_count += batch.listed().len() + batch.more();
        h.notes
            .settle(&SESSION, h.agent.run, batch, AttemptEnding::PerhapsTaken);
    }
    assert_eq!(h.told_count, h.ended.len());
    assert_eq!(
        h.notes.next_step(&SESSION, h.agent.run, h.agent.view()),
        WatcherStep::Stop
    );
}
