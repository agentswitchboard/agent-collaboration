//! Live text to one follower (R37): coalesced, sent about ten times a second on the injected
//! clock, never saved, never numbered.
//!
//! Each open part is followed by its revision and the byte offset the reader already holds.
//! The join's whole-text-so-far sets that offset, so an addition the join already covered is
//! dropped and one that overlaps it is trimmed: nothing is lost or doubled at the join. A new
//! revision starts the part over; text of an older revision is dropped.
//!
//! Offsets are positions in the part's whole text. A running tool's output keeps only its
//! newest bytes up to a cap (D22): when more waits than the cap, the oldest waiting bytes are
//! dropped and the next send starts further on, so a reader sees a gap and keeps the latest
//! window. Its finish carries the whole body.
//!
//! Text waits for the one send deadline, or for its own item's finish, interruption,
//! correction or part close. Another item's saved event, and a record that names the item but
//! leaves it open (an approval wait), never send it early.

use std::collections::BTreeMap;
use std::time::Duration;

use router_clock::ClockInstant;
use switchboard_session_events::{LivePartKind, LiveTextAddition, OpenPartText};
use switchboard_session_payloads::{ItemId, PartId};

use crate::text_bounds::suffix_within;

struct PartProgress {
    kind: LivePartKind,
    revision: u32,
    /// Where the waiting text starts in the part's whole text. It equals the end of what the
    /// reader holds, unless a running tool's oldest waiting bytes were dropped.
    pending_from: usize,
    /// Text waiting for the next send.
    pending: String,
}

impl PartProgress {
    fn known_end(&self) -> usize {
        self.pending_from + self.pending.len()
    }

    /// Sends what waits, as one addition.
    fn take(&mut self, item_id: &ItemId, part_id: &PartId) -> Option<LiveTextAddition> {
        if self.pending.is_empty() {
            return None;
        }
        let text = std::mem::take(&mut self.pending);
        let addition = LiveTextAddition {
            item_id: item_id.clone(),
            part_id: part_id.clone(),
            part_revision: self.revision,
            from_byte: u32::try_from(self.pending_from).unwrap_or(u32::MAX),
            text,
        };
        self.pending_from += addition.text.len();
        Some(addition)
    }
}

pub(crate) struct LiveTextBatcher {
    parts: BTreeMap<(ItemId, PartId), PartProgress>,
    interval: Duration,
    tool_output_cap: usize,
    next_send: Option<ClockInstant>,
}

impl LiveTextBatcher {
    /// A batcher for a reader whose join sent it `joined` (a running tool's newest window).
    pub(crate) fn after_join(
        joined: &[OpenPartText],
        interval: Duration,
        tool_output_cap: usize,
    ) -> Self {
        Self {
            parts: joined
                .iter()
                .map(|part| {
                    (
                        (part.item_id.clone(), part.part_id.clone()),
                        PartProgress {
                            kind: part.kind,
                            revision: part.part_revision,
                            pending_from: part.text.len(),
                            pending: String::new(),
                        },
                    )
                })
                .collect(),
            interval,
            tool_output_cap,
            next_send: None,
        }
    }

    /// When the next coalesced send is due, if any text waits.
    pub(crate) fn next_send(&self) -> Option<ClockInstant> {
        self.next_send
    }

    /// The part starts over, empty, at `revision`; an older or equal revision changes nothing.
    pub(crate) fn begin_revision(
        &mut self,
        item_id: &ItemId,
        part_id: &PartId,
        kind: LivePartKind,
        revision: u32,
    ) {
        let key = (item_id.clone(), part_id.clone());
        if self
            .parts
            .get(&key)
            .is_some_and(|part| part.revision >= revision)
        {
            return;
        }
        self.parts.insert(
            key,
            PartProgress {
                kind,
                revision,
                pending_from: 0,
                pending: String::new(),
            },
        );
    }

    /// Takes one addition into the batch.
    pub(crate) fn add(&mut self, addition: &LiveTextAddition, now: ClockInstant) {
        let Some(part) = self
            .parts
            .get_mut(&(addition.item_id.clone(), addition.part_id.clone()))
        else {
            return;
        };
        if addition.part_revision != part.revision {
            return;
        }
        let from = usize::try_from(addition.from_byte).unwrap_or(usize::MAX);
        let end = from.saturating_add(addition.text.len());
        let known_end = part.known_end();
        if end <= known_end || from > known_end {
            return;
        }
        // The join's text and earlier additions end at char boundaries of the same text, so
        // the overlap is a char boundary of this addition.
        let Some(fresh) = addition.text.get(known_end - from..) else {
            return;
        };
        if fresh.is_empty() {
            return;
        }
        part.pending.push_str(fresh);
        if part.kind == LivePartKind::ToolOutput && part.pending.len() > self.tool_output_cap {
            let kept = suffix_within(&part.pending, self.tool_output_cap).to_owned();
            part.pending_from = end - kept.len();
            part.pending = kept;
        }
        self.next_send.get_or_insert(now.after(self.interval));
    }

    /// The part's item finished: its text goes no further.
    pub(crate) fn close(&mut self, item_id: &ItemId, part_id: &PartId) {
        self.parts.remove(&(item_id.clone(), part_id.clone()));
        self.settle_deadline();
    }

    /// Everything waiting, one addition per part, in part order: the send deadline came.
    pub(crate) fn take_batch(&mut self) -> Vec<LiveTextAddition> {
        self.next_send = None;
        self.parts
            .iter_mut()
            .filter_map(|((item_id, part_id), part)| part.take(item_id, part_id))
            .collect()
    }

    /// What waits for one item's parts only: that item's saved event or close is next.
    pub(crate) fn take_item(&mut self, item_id: &ItemId) -> Vec<LiveTextAddition> {
        let batch = self
            .parts
            .iter_mut()
            .filter(|((item, _), _)| item == item_id)
            .filter_map(|((item, part_id), part)| part.take(item, part_id))
            .collect();
        self.settle_deadline();
        batch
    }

    /// No deadline while nothing waits.
    fn settle_deadline(&mut self) {
        if self.parts.values().all(|part| part.pending.is_empty()) {
            self.next_send = None;
        }
    }
}

#[cfg(test)]
#[path = "live_text_batcher_test.rs"]
mod tests;
