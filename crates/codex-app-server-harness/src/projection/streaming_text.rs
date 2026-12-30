//! Incremental JSON byte accounting. Only publication materializes a contiguous draft.
use session_event_model::item_size_bounds::{
    MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL, RUNNING_OUTPUT_TAIL, encoded_text_bytes,
};
use std::collections::VecDeque;
use switchboard_session_payloads::BoundedText;

#[derive(Default, PartialEq, Eq)]
pub(crate) struct StreamingText {
    head: String,
    tail: VecDeque<char>,
    head_cost: usize,
    tail_cost: usize,
    full: u64,
    published: u64,
}
fn cost(c: char) -> usize {
    encoded_text_bytes(c.encode_utf8(&mut [0; 4]))
}
impl StreamingText {
    pub fn append(&mut self, piece: &str, output: bool) {
        let (prefix, suffix) = if output {
            (0, RUNNING_OUTPUT_TAIL)
        } else {
            (MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL)
        };
        self.full = self
            .full
            .saturating_add(u64::try_from(piece.len()).unwrap_or(u64::MAX));
        for c in piece.chars() {
            let bytes = cost(c);
            if self.tail.is_empty() && self.head_cost + bytes <= prefix {
                self.head_cost += bytes;
                self.head.push(c);
            } else {
                self.tail.push_back(c);
                self.tail_cost += bytes;
                while self.tail_cost > suffix {
                    let Some(old) = self.tail.pop_front() else {
                        break;
                    };
                    self.tail_cost -= cost(old);
                }
            }
        }
    }
    pub fn snapshot(&mut self) -> Option<BoundedText> {
        // Whole drafts replace one another. Batch tiny increments after the first
        // visible piece so a long response does not copy its prefix on every token.
        let threshold = self.published.clamp(1, 16 * 1024);
        if self.full.saturating_sub(self.published) < threshold {
            return None;
        }
        self.published = self.full;
        let mut text = self.head.clone();
        text.extend(self.tail.iter());
        if u64::try_from(text.len()).ok() == Some(self.full) {
            Some(BoundedText::whole(text))
        } else {
            BoundedText::cut(text, self.full.into()).ok()
        }
    }
}
