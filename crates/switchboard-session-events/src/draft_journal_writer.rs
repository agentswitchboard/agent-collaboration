//! Text in progress saved at intervals (R46, A14, R48).
//!
//! Live text reaches readers at once; the draft journal is only what a restart can recover.
//! Each open part keeps the whole text it was last told and the text its journal holds. The
//! first change opens a save window. All changed parts share one forced group when it closes.
//! While the rollout is `ReplaceOnly` every row is a `Replace` of the whole text; once `Append`
//! is enabled, a row that only adds to the saved text is an `Append` of what was added. A row
//! whose save was not confirmed may still have landed, so the part's journal is read back
//! before its next row: no row is saved twice or on a revision the journal does not have. A
//! journal read back cut to the item limit holds only the text's kept start and end, so its next
//! row replaces the whole text.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use router_clock::ClockInstant;
use switchboard_session_log::{
    DraftLayout, DraftPart, DraftRefusal, DraftRowInput, SessionLogHistoryId, SessionLogKey,
};
use switchboard_session_payloads::ItemId;
use tokio::sync::{Notify, oneshot};
use tokio_util::sync::CancellationToken;

use crate::session_log_writer::{DraftSaveFailure, SessionLogWriter};
use crate::session_saves::RetryDelay;

/// The target interval between draft saves (A14: a target, measured by A12, not a promise).
pub const DRAFT_SAVE_TICK: Duration = Duration::from_millis(100);

/// Which row layouts draft saves may use (R46). `Replace` is proven first; `Append` is enabled
/// only after its durability and recovery are proven on the same writer (V37).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DraftLayoutRollout {
    /// Every row is one `Replace` of the part's whole text so far.
    ReplaceOnly,
    /// A row that only adds to the saved text is an `Append`; any other row is a `Replace`.
    ReplaceThenAppend,
}

/// One open part of one item in one session.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct DraftPartKey {
    pub session_key: SessionLogKey,
    pub item_id: ItemId,
    pub part: DraftPart,
}

/// What one tick did.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DraftTickReport {
    /// Parts whose row was confirmed saved.
    pub saved: Vec<DraftPartKey>,
    /// Parts whose row the journal refused; a refused part's journal is read back next tick,
    /// or the part is dropped when its item is no longer open or its attempt is old.
    pub refused: Vec<(DraftPartKey, DraftRefusal)>,
    /// Parts whose save or journal read-back failed. Their text waits for the next retry.
    pub not_saved: Vec<DraftPartKey>,
}

/// What the part's journal is known to hold.
#[derive(Clone, Debug, Eq, PartialEq)]
enum JournalState {
    /// The journal's newest row for this attempt makes `revision`, whose text is `text`.
    Known { revision: u64, text: String },
    /// Read back from a journal whose text was cut to the item limit: only its kept start and
    /// end are known, not the whole text it stands for, so the next row replaces it whole and
    /// never appends to it.
    KnownCut { revision: u64 },
    /// A save was not confirmed; the journal is read back before the next row.
    Unknown,
}

struct PartJournal {
    attempt: u32,
    live_text: String,
    /// When the oldest text not yet saved was told; `None` when the journal holds it all.
    oldest_unsaved_at: Option<ClockInstant>,
    /// Set while a row is in flight: when text changed after that row's snapshot.
    changed_during_flight: Option<ClockInstant>,
    in_flight: bool,
    journal: JournalState,
    /// The session history the part's text was told in. A row for a history the session no
    /// longer has is refused, and the part is dropped.
    history: SessionLogHistoryId,
}

impl PartJournal {
    fn new(attempt: u32, history: SessionLogHistoryId) -> Self {
        Self {
            attempt,
            live_text: String::new(),
            oldest_unsaved_at: None,
            changed_during_flight: None,
            in_flight: false,
            history,
            journal: JournalState::Known {
                revision: 0,
                text: String::new(),
            },
        }
    }

    fn text_changed(&mut self, now: ClockInstant) {
        if self.in_flight {
            self.changed_during_flight.get_or_insert(now);
        } else if matches!(&self.journal, JournalState::Known { text, .. } if *text == self.live_text)
        {
            // The edit was undone before the window closed.
            self.oldest_unsaved_at = None;
            return;
        }
        self.oldest_unsaved_at.get_or_insert(now);
    }
}

/// A row submitted this tick, and the text it makes once saved. Its answer belongs to the
/// buffered part only while that part is still the same history and attempt.
struct SubmittedRow {
    key: DraftPartKey,
    history: SessionLogHistoryId,
    attempt: u32,
    revision: u64,
    text_after: String,
    answer: oneshot::Receiver<Result<switchboard_session_log::DraftSaved, DraftSaveFailure>>,
}

/// Saves every open part's text so far through the one session-log writer.
pub struct DraftJournalWriter {
    writer: Arc<SessionLogWriter>,
    rollout: DraftLayoutRollout,
    parts: Mutex<BTreeMap<DraftPartKey, PartJournal>>,
    parts_changed: Notify,
}

impl DraftJournalWriter {
    #[must_use]
    pub fn new(writer: Arc<SessionLogWriter>, rollout: DraftLayoutRollout) -> Self {
        Self {
            writer,
            rollout,
            parts: Mutex::default(),
            parts_changed: Notify::new(),
        }
    }

    /// The part's whole text so far for `attempt`, told in `history`: the session history the
    /// text belongs to, never looked up later. A newer attempt or another history starts the
    /// part over; text from an older attempt is ignored.
    pub fn note_text(
        &self,
        key: DraftPartKey,
        history: &SessionLogHistoryId,
        attempt: u32,
        text_so_far: &str,
    ) {
        let now = self.writer.clock().monotonic_now();
        let mut parts = self.lock();
        let part = parts
            .entry(key)
            .or_insert_with(|| PartJournal::new(attempt, history.clone()));
        if attempt < part.attempt && &part.history == history {
            return;
        }
        let was_unsaved = part.oldest_unsaved_at.is_some();
        if attempt != part.attempt || &part.history != history {
            *part = PartJournal::new(attempt, history.clone());
        }
        if part.live_text != text_so_far {
            text_so_far.clone_into(&mut part.live_text);
            part.text_changed(now);
        }
        if was_unsaved != part.oldest_unsaved_at.is_some() {
            drop(parts);
            self.parts_changed.notify_one();
        }
    }

    /// Returns false if the live publisher needs to supply a fresh full prefix.
    pub(crate) fn append_text(
        &self,
        key: DraftPartKey,
        history: &SessionLogHistoryId,
        attempt: u32,
        from_byte: usize,
        delta: &str,
    ) -> bool {
        if delta.is_empty() {
            return true;
        }
        let now = self.writer.clock().monotonic_now();
        let mut parts = self.lock();
        let part = if from_byte == 0 {
            let part = parts
                .entry(key)
                .or_insert_with(|| PartJournal::new(attempt, history.clone()));
            if &part.history != history || attempt > part.attempt {
                *part = PartJournal::new(attempt, history.clone());
            }
            part
        } else if let Some(part) = parts.get_mut(&key) {
            part
        } else {
            return false;
        };
        if &part.history != history || part.attempt != attempt || part.live_text.len() != from_byte
        {
            return false;
        }
        let was_unsaved = part.oldest_unsaved_at.is_some();
        part.live_text.push_str(delta);
        part.text_changed(now);
        if was_unsaved != part.oldest_unsaved_at.is_some() {
            drop(parts);
            self.parts_changed.notify_one();
        }
        true
    }

    /// The item finished or was interrupted: its finish save deletes its rows, so its parts
    /// are no longer saved.
    pub fn forget_item(&self, session_key: &SessionLogKey, item_id: &ItemId) {
        self.forget_parts(|key| &key.session_key == session_key && &key.item_id == item_id);
    }

    /// A replaced history leaves no buffered text for this session, even if item ids recur.
    pub fn forget_session(&self, session_key: &SessionLogKey) {
        self.forget_parts(|key| &key.session_key == session_key);
    }

    fn forget_parts(&self, matches: impl Fn(&DraftPartKey) -> bool) {
        let mut removed_unsaved = false;
        self.lock().retain(|key, part| {
            let remove = matches(key);
            removed_unsaved |= remove && part.oldest_unsaved_at.is_some();
            !remove
        });
        if removed_unsaved {
            self.parts_changed.notify_one();
        }
    }

    /// Saves every changed part as one row, all in the same forced group, and waits for the
    /// answers.
    pub async fn save_due(&self) -> DraftTickReport {
        let mut report = DraftTickReport::default();
        self.read_back_unknown_journals(&mut report).await;
        let rows = self.submit_changed_parts();
        for row in rows {
            let answer = row
                .answer
                .await
                .unwrap_or(Err(DraftSaveFailure::WriterStopped));
            let mut parts = self.lock();
            let Some(part) = parts.get_mut(&row.key) else {
                continue;
            };
            // A part told text in another history or attempt since the row was submitted is
            // a new part: the old row's answer, a refusal included, is not about it.
            if part.history != row.history || part.attempt != row.attempt {
                continue;
            }
            part.in_flight = false;
            match answer {
                Ok(_saved) => {
                    let all_saved = part.live_text == row.text_after;
                    part.journal = JournalState::Known {
                        revision: row.revision,
                        text: row.text_after,
                    };
                    part.oldest_unsaved_at = if all_saved {
                        None
                    } else {
                        part.changed_during_flight
                    };
                    part.changed_during_flight = None;
                    report.saved.push(row.key);
                }
                Err(DraftSaveFailure::Refused(
                    refusal @ (DraftRefusal::ItemNotOpen
                    | DraftRefusal::OldAttempt
                    | DraftRefusal::ReplacedHistory),
                )) => {
                    parts.remove(&row.key);
                    report.refused.push((row.key, refusal));
                }
                Err(DraftSaveFailure::Refused(refusal)) => {
                    part.journal = JournalState::Unknown;
                    report.refused.push((row.key, refusal));
                }
                Err(DraftSaveFailure::NotSaved(_) | DraftSaveFailure::WriterStopped) => {
                    part.journal = JournalState::Unknown;
                    report.not_saved.push(row.key);
                }
            }
        }
        report
    }

    fn has_unsaved_text(&self) -> bool {
        self.lock()
            .values()
            .any(|part| part.oldest_unsaved_at.is_some())
    }

    /// Wait for the first change, then save once per window until caught up.
    pub async fn run(self: Arc<Self>, shutdown: CancellationToken) {
        let mut retry = RetryDelay::default();
        let mut window = DRAFT_SAVE_TICK;
        loop {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                () = self.wait_for_save_window(window) => {}
            }
            let report = self.save_due().await;
            // Any confirmed write shows the disk is accepting rows again. A
            // refusal concerns the part's state and says nothing about the disk.
            if !report.saved.is_empty() {
                retry = RetryDelay::default();
                window = DRAFT_SAVE_TICK;
            } else if !report.not_saved.is_empty() {
                window = retry.next_pause().max(DRAFT_SAVE_TICK);
            }
        }
    }

    // A notification can outlive the change that sent it. Recheck the parts before
    // arming the clock and when a finish or history replacement can cancel the wait.
    async fn wait_for_save_window(&self, delay: Duration) {
        loop {
            while !self.has_unsaved_text() {
                self.parts_changed.notified().await;
            }
            // Further changes share this deadline, even across sessions.
            let mut window = self.writer.clock().sleep_for(delay);
            loop {
                tokio::select! {
                    biased;
                    () = &mut window => return,
                    () = self.parts_changed.notified() => {
                        if !self.has_unsaved_text() {
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Reads back each journal whose last save was not confirmed.
    async fn read_back_unknown_journals(&self, report: &mut DraftTickReport) {
        let unknown: Vec<_> = self
            .lock()
            .iter()
            .filter(|(_, part)| part.journal == JournalState::Unknown && !part.in_flight)
            .map(|(key, part)| (key.clone(), part.history.clone(), part.attempt))
            .collect();
        for (key, history, attempt) in unknown {
            let result = self
                .writer
                .draft_texts(&key.session_key, &key.item_id)
                .await;
            let mut parts = self.lock();
            let Some(part) = parts.get_mut(&key) else {
                continue;
            };
            if part.history != history
                || part.attempt != attempt
                || part.journal != JournalState::Unknown
            {
                continue;
            }
            let Ok(texts) = result else {
                report.not_saved.push(key);
                continue;
            };
            part.journal = texts
                .into_iter()
                .find(|draft| draft.part == key.part && draft.attempt == attempt)
                .map_or(
                    JournalState::Known {
                        revision: 0,
                        text: String::new(),
                    },
                    |draft| match draft.full_bytes {
                        Some(_cut) => JournalState::KnownCut {
                            revision: draft.revision,
                        },
                        None => JournalState::Known {
                            revision: draft.revision,
                            text: draft.text,
                        },
                    },
                );
        }
    }

    fn submit_changed_parts(&self) -> Vec<SubmittedRow> {
        let captured_at_ms = self.writer.clock().utc_now().timestamp_millis();
        let mut parts = self.lock();
        let mut rows = Vec::new();
        for (key, part) in parts.iter_mut() {
            let history = &part.history;
            let Some(oldest_unsaved_at) = part.oldest_unsaved_at else {
                continue;
            };
            let (revision, saved_text) = match &part.journal {
                JournalState::Known { revision, text } => (revision, Some(text.as_str())),
                JournalState::KnownCut { revision } => (revision, None),
                JournalState::Unknown => continue,
            };
            if part.in_flight {
                continue;
            }
            if saved_text == Some(part.live_text.as_str()) {
                part.oldest_unsaved_at = None;
                continue;
            }
            let (layout, row_text) = match saved_text {
                Some(saved_text) => self.row_for(*revision, saved_text, &part.live_text),
                None => (DraftLayout::Replace, part.live_text.clone()),
            };
            let input = DraftRowInput {
                session_key: key.session_key.clone(),
                history_id: history.clone(),
                item_id: key.item_id.clone(),
                part: key.part,
                attempt: part.attempt,
                revision: revision.saturating_add(1),
                extends_revision: *revision,
                layout,
                text: row_text,
                captured_at_ms,
            };
            let revision = input.revision;
            match self.writer.submit_draft(input, oldest_unsaved_at) {
                Ok(answer) => {
                    part.in_flight = true;
                    rows.push(SubmittedRow {
                        key: key.clone(),
                        history: part.history.clone(),
                        attempt: part.attempt,
                        revision,
                        text_after: part.live_text.clone(),
                        answer,
                    });
                }
                Err(_queue_full_or_stopped) => {}
            }
        }
        rows
    }

    /// The row that turns the saved text into the live text under the rollout.
    fn row_for(&self, revision: u64, saved: &str, live: &str) -> (DraftLayout, String) {
        match self.rollout {
            DraftLayoutRollout::ReplaceThenAppend if revision > 0 => live
                .strip_prefix(saved)
                .map_or((DraftLayout::Replace, live.to_owned()), |added| {
                    (DraftLayout::Append, added.to_owned())
                }),
            DraftLayoutRollout::ReplaceOnly | DraftLayoutRollout::ReplaceThenAppend => {
                (DraftLayout::Replace, live.to_owned())
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<DraftPartKey, PartJournal>> {
        self.parts.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "draft_journal_writer_test.rs"]
mod tests;
