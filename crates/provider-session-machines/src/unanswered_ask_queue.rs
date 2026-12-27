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
//! A message the run surely did not take is kept, and tried again once the open
//! asks came down to none again or a turn ended. An idle run may see neither, so
//! there the cause of the refusal can end it too: an earlier send of the session
//! that still held it is over, or a run busy with work of its own changed. None
//! of these follows from the refused attempt itself, so a refusing run is never
//! asked in a loop. A message the run took, or may have taken, is done.
//!
//! Notes belong to one run. A replaced run's notes are dropped, never moved to
//! its replacement. Nothing here is durable.

use std::collections::BTreeMap;

use crate::session_turn_machine::TurnId;

/// The most ordinary notes one message lists; it only counts the ones past them.
/// Notes that carry a person's answer are never collapsed into `more`.
pub const MAX_LISTED_NOTES: usize = 8;

/// Target payload byte budget for one correction prompt. A batch that grows
/// beyond this budget is split across follow-up prompts; at least one note is
/// always sent per prompt so nothing is dropped or stalled.
pub const MAX_CORRECTION_MESSAGE_BYTES: usize = 256 * 1024;

/// Fixed envelope allowance reserved for the correction header and advice text.
const CORRECTION_ENVELOPE_BYTES: usize = 512;

/// Classifies a queued note for ordering and prompt-size splitting.
pub trait UnansweredAskNote {
    /// True when the note carries a person's answer: never collapsed into `more`,
    /// always ordered ahead of ordinary notes.
    fn carries_answer(&self) -> bool {
        false
    }

    /// Approximate encoded byte size of this note in a correction message.
    fn encoded_bytes(&self) -> usize {
        0
    }
}

#[cfg(test)]
impl UnansweredAskNote for u32 {}

/// The notes of one message: answer-carrying notes first (in arrival order),
/// followed by ordinary notes (in arrival order, up to `MAX_LISTED_NOTES`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnansweredAskBatch<Note> {
    listed: Vec<Note>,
    answer_count: usize,
    more: usize,
}

impl<Note> Default for UnansweredAskBatch<Note> {
    fn default() -> Self {
        Self {
            listed: Vec::new(),
            answer_count: 0,
            more: 0,
        }
    }
}

impl<Note> UnansweredAskBatch<Note> {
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

impl<Note: UnansweredAskNote> UnansweredAskBatch<Note> {
    fn add(&mut self, note: Note) {
        if note.carries_answer() {
            self.listed.insert(self.answer_count, note);
            self.answer_count += 1;
            return;
        }
        let other_count = self.listed.len().saturating_sub(self.answer_count);
        if other_count < MAX_LISTED_NOTES {
            self.listed.push(note);
        } else {
            self.more += 1;
        }
    }

    /// `self` first, then `later`, keeping all answer-carrying notes ahead of
    /// ordinary notes and preserving arrival order within each group.
    fn merge(self, later: Self) -> Self {
        let mut combined = Self::default();
        for note in self.listed {
            combined.add(note);
        }
        combined.more += self.more;
        for note in later.listed {
            combined.add(note);
        }
        combined.more += later.more;
        combined
    }

    /// Takes a leading prefix that fits within `max_bytes` (always at least one
    /// note when non-empty). Remaining notes stay in `self` for a follow-up prompt.
    fn take_within(&mut self, max_bytes: usize) -> Self {
        if self.listed.is_empty() {
            return Self::default();
        }
        let budget = max_bytes.saturating_sub(CORRECTION_ENVELOPE_BYTES);
        let mut take_count = 0_usize;
        let mut used_bytes = 0_usize;
        for note in &self.listed {
            let entry_bytes = note.encoded_bytes();
            if take_count > 0 && used_bytes.saturating_add(entry_bytes) > budget {
                break;
            }
            used_bytes = used_bytes.saturating_add(entry_bytes);
            take_count += 1;
        }
        let remaining = self.listed.split_off(take_count);
        let taken = std::mem::replace(&mut self.listed, remaining);
        let taken_answers = take_count.min(self.answer_count);
        self.answer_count = self.answer_count.saturating_sub(taken_answers);
        let taken_more = if self.listed.is_empty() {
            std::mem::take(&mut self.more)
        } else {
            0
        };
        Self {
            listed: taken,
            answer_count: taken_answers,
            more: taken_more,
        }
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
    /// It was not sent: an earlier send of the session still holds it. The run
    /// doesn't show when that is over.
    HeldByEarlierSend,
    /// It was not sent: the run was busy with work of its own, or no longer
    /// stood where the message was meant to go. Its owner took nothing in, so
    /// the attempt itself did not change the run.
    RunBusy,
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
    /// An attempt was refused while the run stood at `at`. The end of a turn
    /// opens it, and so does `also`.
    Shut {
        at: RunView,
        also: Option<Reopens>,
    },
}

/// What ends the cause of a refusal, besides the end of a turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Reopens {
    HoldReleased,
    RunChanged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Attempt {
    at: RunView,
    /// What was reported after this attempt began.
    asks_cleared: bool,
    hold_released: bool,
    run_changed: bool,
}

impl Attempt {
    /// The gate behind a refusal whose cause ends with `also`. What was already
    /// reported while the attempt was out counts.
    const fn gate_after_refusal(self, also: Option<Reopens>) -> Gate {
        let already = match also {
            None => false,
            Some(Reopens::HoldReleased) => self.hold_released,
            Some(Reopens::RunChanged) => self.run_changed,
        };
        if self.asks_cleared || already {
            Gate::Open
        } else {
            Gate::Shut { at: self.at, also }
        }
    }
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
    max_batch_bytes: usize,
}

impl<Key, Run, Note> Default for UnansweredAskNotes<Key, Run, Note> {
    fn default() -> Self {
        Self::with_max_batch_bytes(MAX_CORRECTION_MESSAGE_BYTES)
    }
}

impl<Key, Run, Note> UnansweredAskNotes<Key, Run, Note> {
    /// Creates a queue that splits any batch exceeding `max_batch_bytes` across
    /// consecutive correction prompts without dropping notes.
    #[must_use]
    pub const fn with_max_batch_bytes(max_batch_bytes: usize) -> Self {
        Self {
            sessions: BTreeMap::new(),
            max_batch_bytes,
        }
    }
}

impl<Key: Ord + Clone, Run: Ord + Copy, Note: UnansweredAskNote>
    UnansweredAskNotes<Key, Run, Note>
{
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
                attempt.asks_cleared = true;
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
        if let Gate::Shut { at, .. } = notes.gate
            && turn_ended_since(at, view)
        {
            notes.gate = Gate::Open;
        }
        if notes.gate != Gate::Open || notes.open_asks > 0 || !view.takes_message {
            return WatcherStep::Wait;
        }
        notes.attempt = Some(Attempt {
            at: view,
            asks_cleared: false,
            hold_released: false,
            run_changed: false,
        });
        let batch = notes.waiting.take_within(self.max_batch_bytes);
        WatcherStep::Send {
            batch,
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
        let also = match ending {
            AttemptEnding::PerhapsTaken => return,
            AttemptEnding::NotTaken => None,
            AttemptEnding::HeldByEarlierSend => Some(Reopens::HoldReleased),
            // Inside a turn its end is what the message waits for.
            AttemptEnding::RunBusy if attempt.at.turn.is_some() => None,
            AttemptEnding::RunBusy => Some(Reopens::RunChanged),
        };
        let arrived = std::mem::take(&mut notes.waiting);
        notes.waiting = batch.merge(arrived);
        notes.gate = attempt.gate_after_refusal(also);
    }

    /// A send that held the session is over. It may have been another one's.
    pub fn hold_released(&mut self, key: &Key, run: Run) {
        self.reopen(key, run, Reopens::HoldReleased);
    }

    /// The run changed since its watcher last looked at it.
    pub fn run_changed(&mut self, key: &Key, run: Run) {
        self.reopen(key, run, Reopens::RunChanged);
    }

    fn reopen(&mut self, key: &Key, run: Run, reported: Reopens) {
        let Some(notes) = self.sessions.get_mut(key).filter(|notes| notes.run == run) else {
            return;
        };
        if let Some(attempt) = &mut notes.attempt {
            match reported {
                Reopens::HoldReleased => attempt.hold_released = true,
                Reopens::RunChanged => attempt.run_changed = true,
            }
        }
        if matches!(notes.gate, Gate::Shut { also: Some(also), .. } if also == reported) {
            notes.gate = Gate::Open;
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

#[cfg(test)]
#[path = "unanswered_ask_queue_answers_test.rs"]
mod answer_splitting_tests;
