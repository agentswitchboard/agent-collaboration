//! Live text to one follower (R37): coalesced, sent about ten times a second on the injected
//! clock, never saved, never numbered.
//!
//! Each open part is followed by its revision and the byte offset the reader already holds.
//! The join's whole-text-so-far sets that offset, so an addition the join already covered is
//! dropped and one that overlaps it is trimmed: nothing is lost or doubled at the join. A new
//! revision starts the part over; text of an older revision is dropped. A running tool's
//! output is sent only up to a fixed cap; its finish carries the whole body.

use std::collections::BTreeMap;
use std::time::Duration;

use router_clock::ClockInstant;
use switchboard_session_events::{LivePartKind, LiveTextAddition, OpenPartText};
use switchboard_session_payloads::{ItemId, PartId};

use crate::text_bounds::prefix_within;

struct PartProgress {
    kind: LivePartKind,
    revision: u32,
    /// The bytes of this revision the reader holds: sent, or covered by the join's whole text.
    held_to: usize,
    /// Text after `held_to` waiting for the next send.
    pending: String,
}

impl PartProgress {
    fn known_end(&self) -> usize {
        self.held_to + self.pending.len()
    }
}

pub(crate) struct LiveTextBatcher {
    parts: BTreeMap<(ItemId, PartId), PartProgress>,
    interval: Duration,
    tool_output_cap: usize,
    next_send: Option<ClockInstant>,
}

impl LiveTextBatcher {
    /// A batcher for a reader whose join sent it `joined` whole.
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
                            held_to: part.text.len(),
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
                held_to: 0,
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
        let Some(mut fresh) = addition.text.get(known_end - from..) else {
            return;
        };
        if part.kind == LivePartKind::ToolOutput {
            fresh = prefix_within(fresh, self.tool_output_cap.saturating_sub(known_end));
        }
        if fresh.is_empty() {
            return;
        }
        part.pending.push_str(fresh);
        self.next_send.get_or_insert(now.after(self.interval));
    }

    /// The part's item finished: its text goes no further.
    pub(crate) fn close(&mut self, item_id: &ItemId, part_id: &PartId) {
        self.parts.remove(&(item_id.clone(), part_id.clone()));
    }

    /// Everything waiting, one addition per part, in part order.
    pub(crate) fn take_batch(&mut self) -> Vec<LiveTextAddition> {
        self.next_send = None;
        let mut batch = Vec::new();
        for ((item_id, part_id), part) in &mut self.parts {
            if part.pending.is_empty() {
                continue;
            }
            let text = std::mem::take(&mut part.pending);
            batch.push(LiveTextAddition {
                item_id: item_id.clone(),
                part_id: part_id.clone(),
                part_revision: part.revision,
                from_byte: u32::try_from(part.held_to).unwrap_or(u32::MAX),
                text: text.clone(),
            });
            part.held_to += text.len();
        }
        batch
    }
}

#[cfg(test)]
#[path = "live_text_batcher_test.rs"]
mod tests;
