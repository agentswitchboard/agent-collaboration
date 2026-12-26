#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! When a run is told that nobody refused its asks (T-0185), as a pure state
//! machine with no I/O.
//!
//! Some programs show every ask that ended without an answer as a refusal, so
//! the Router corrects it with one message in the same session. Such a program
//! refuses any message while another of its asks is open, so the run's note
//! waits here until none is. The harness reports the number of open asks after
//! every change, with an order counter: reports can overtake each other, and an
//! older one is ignored.
//!
//! A message the run surely did not take is kept, and tried again only once the
//! open asks came down to none again or a turn ended. Neither can follow from
//! the refused attempt itself, so a refusing run is never asked in a loop. A
//! message the run took, or may have taken, is done.
//!
//! Notes belong to one run. A replaced run's notes are dropped, never moved to
//! its replacement. Nothing here is durable.

use std::collections::BTreeMap;

use crate::session_turn_machine::TurnId;

/// The most notes one message lists; it only counts the ones past them.
pub const MAX_LISTED_NOTES: usize = 8;

/// The notes of one message, in the order their asks ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnansweredAskBatch<Note> {
    listed: Vec<Note>,
    more: usize,
}

impl<Note> Default for UnansweredAskBatch<Note> {
    fn default() -> Self {
        Self {
            listed: Vec::new(),
            more: 0,
        }
    }
}

impl<Note> UnansweredAskBatch<Note> {
    fn add(&mut self, note: Note) {
        if self.listed.len() < MAX_LISTED_NOTES {
            self.listed.push(note);
        } else {
            self.more += 1;
        }
    }

    /// `self` first, then `later`.
    fn merge(mut self, later: Self) -> Self {
        for note in later.listed {
            self.add(note);
        }
        self.more += later.more;
        self
    }

    #[must_use]
    pub fn listed(&self) -> &[Note] {
        &self.listed
    }

    /// How many asks ended besides the listed ones.
    #[must_use]
    pub const fn more(&self) -> usize {
        self.more
    }

    fn is_empty(&self) -> bool {
        self.listed.is_empty()
    }
}

/// What the run's owner shows of it now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunView {
    /// The turn under way, also while it is being cancelled.
    pub turn: Option<TurnId>,
    /// The last turn that ended on this run.
    pub last_ended: Option<TurnId>,
    /// Whether the run takes a message now: no cancel, setting change or queued
    /// prompt is in the way.
    pub takes_message: bool,
}

/// Where a message goes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MessagePlacement {
    IntoTurn(TurnId),
    NewTurn,
}

/// What the run's watcher does now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WatcherStep<Note> {
    /// Send one message for the whole batch, then `settle` it.
    Send {
        batch: UnansweredAskBatch<Note>,
        placement: MessagePlacement,
    },
    /// Look again after the run or its open asks changed.
    Wait,
    /// Nothing waits for this run.
    Stop,
}

/// How one attempt ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttemptEnding {
    /// The run took the message, or may have: it is never sent again.
    PerhapsTaken,
    /// The run surely did not take it.
    NotTaken,
}

/// Whether keeping a note calls for a new watcher.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoteKept {
    StartWatcher,
    Watched,
    /// The session already has a later run: nothing was kept.
    Stale,
}

/// When the waiting notes may be tried.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gate {
    Open,
    /// An attempt was refused while the run stood at `at`.
    ShutUntilTurnEnds {
        at: RunView,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Attempt {
    at: RunView,
    /// The open asks came down to none after this attempt began.
    asks_cleared_since: bool,
}

struct RunNotes<Run, Note> {
    run: Run,
    open_asks: usize,
    last_order: u64,
    waiting: UnansweredAskBatch<Note>,
    watched: bool,
    attempt: Option<Attempt>,
    gate: Gate,
}

impl<Run, Note> RunNotes<Run, Note> {
    fn of(run: Run) -> Self {
        Self {
            run,
            open_asks: 0,
            last_order: 0,
            waiting: UnansweredAskBatch::default(),
            watched: false,
            attempt: None,
            gate: Gate::Open,
        }
    }
}

/// Every run's notes on this Mac, keyed by session.
pub struct UnansweredAskNotes<Key, Run, Note> {
    sessions: BTreeMap<Key, RunNotes<Run, Note>>,
}

impl<Key, Run, Note> Default for UnansweredAskNotes<Key, Run, Note> {
    fn default() -> Self {
        Self {
            sessions: BTreeMap::new(),
        }
    }
}

impl<Key: Ord + Clone, Run: Ord + Copy, Note> UnansweredAskNotes<Key, Run, Note> {
    /// Records that `run` has `open` asks waiting, as the harness counted it at
    /// `order`. A later run replaces the session's earlier one and its notes.
    pub fn open_asks(&mut self, key: &Key, run: Run, open: usize, order: u64) {
        let Some(notes) = self.notes_of(key, run) else {
            return;
        };
        if order <= notes.last_order {
            return;
        }
        notes.last_order = order;
        notes.open_asks = open;
        if open == 0 {
            notes.gate = Gate::Open;
            if let Some(attempt) = &mut notes.attempt {
                attempt.asks_cleared_since = true;
            }
        }
    }

    /// Keeps `note` for `run` once the agent has its answer.
    pub fn ask_ended(&mut self, key: &Key, run: Run, note: Note) -> NoteKept {
        let Some(notes) = self.notes_of(key, run) else {
            return NoteKept::Stale;
        };
        notes.waiting.add(note);
        if std::mem::replace(&mut notes.watched, true) {
            NoteKept::Watched
        } else {
            NoteKept::StartWatcher
        }
    }

    /// The next step of `run`'s watcher while its owner shows `view`. After
    /// `Stop` the run has no watcher.
    pub fn next_step(&mut self, key: &Key, run: Run, view: RunView) -> WatcherStep<Note> {
        let Some(notes) = self
            .sessions
            .get_mut(key)
            .filter(|notes| notes.run == run && notes.watched)
        else {
            return WatcherStep::Stop;
        };
        if notes.attempt.is_some() {
            return WatcherStep::Wait;
        }
        if notes.waiting.is_empty() {
            notes.watched = false;
            return WatcherStep::Stop;
        }
        if let Gate::ShutUntilTurnEnds { at } = notes.gate
            && turn_ended_since(at, view)
        {
            notes.gate = Gate::Open;
        }
        if notes.gate != Gate::Open || notes.open_asks > 0 || !view.takes_message {
            return WatcherStep::Wait;
        }
        notes.attempt = Some(Attempt {
            at: view,
            asks_cleared_since: false,
        });
        WatcherStep::Send {
            batch: std::mem::take(&mut notes.waiting),
            placement: view
                .turn
                .map_or(MessagePlacement::NewTurn, MessagePlacement::IntoTurn),
        }
    }

    /// Records how the attempt to send `batch` to `run` ended.
    pub fn settle(
        &mut self,
        key: &Key,
        run: Run,
        batch: UnansweredAskBatch<Note>,
        ending: AttemptEnding,
    ) {
        let Some(notes) = self.sessions.get_mut(key).filter(|notes| notes.run == run) else {
            // The run was replaced: its notes went with it.
            return;
        };
        let Some(attempt) = notes.attempt.take() else {
            return;
        };
        match ending {
            AttemptEnding::PerhapsTaken => {}
            AttemptEnding::NotTaken => {
                let arrived = std::mem::take(&mut notes.waiting);
                notes.waiting = batch.merge(arrived);
                if !attempt.asks_cleared_since {
                    notes.gate = Gate::ShutUntilTurnEnds { at: attempt.at };
                }
            }
        }
    }

    /// Drops the notes of `run` once that run is gone; a later run's stay.
    pub fn discard(&mut self, key: &Key, run: Run) {
        if self.sessions.get(key).is_some_and(|notes| notes.run == run) {
            self.sessions.remove(key);
        }
    }

    /// The session's notes when `run` is its latest run, or `None` for an
    /// earlier one.
    fn notes_of(&mut self, key: &Key, run: Run) -> Option<&mut RunNotes<Run, Note>> {
        let notes = self
            .sessions
            .entry(key.clone())
            .or_insert_with(|| RunNotes::of(run));
        if notes.run > run {
            return None;
        }
        if notes.run < run {
            *notes = RunNotes::of(run);
        }
        Some(notes)
    }
}

/// Whether a turn ended between the two views of one run.
fn turn_ended_since(before: RunView, now: RunView) -> bool {
    now.last_ended != before.last_ended || (before.turn.is_some() && now.turn != before.turn)
}

#[cfg(test)]
#[path = "unanswered_ask_queue_test.rs"]
mod tests;
