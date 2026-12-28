//! One follower's bounded queue of live frames (R39).
//!
//! The writer never waits for a reader: a pump moves the session's live stream into this
//! queue, and when the frames a reader has not taken would pass its byte budget, or the
//! reader fell behind the live stream itself, the reader is cut off with a last frame
//! instead. Other readers and the writer carry on.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use switchboard_session_calls::{StartAgainReason, UnavailableReason};
use switchboard_session_payloads::{BoundedText, ItemId, PartId, SessionEventRecord};
use tokio::sync::Notify;
use workspace_ids::HistoryId;

/// How a follow stream ends, before it is addressed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StreamEnding {
    Refused,
    StartAgain(StartAgainReason),
    Unavailable(UnavailableReason),
    CancelledOrTimedOut,
}

/// A frame before its ordinal is given at release.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum FrameBody {
    WaitingListChanged,
    Event {
        history_id: HistoryId,
        event: u64,
        record: SessionEventRecord,
    },
    Baseline {
        history_id: HistoryId,
        as_of: u64,
        open_turn_id: Option<switchboard_session_payloads::TurnId>,
        items: Vec<switchboard_session_payloads::Item>,
    },
    OpenText {
        item_id: ItemId,
        part_id: PartId,
        part_revision: u32,
        text: BoundedText,
    },
    TextAddition {
        item_id: ItemId,
        part_id: PartId,
        part_revision: u32,
        from_byte: u32,
        text: String,
    },
    End(StreamEnding),
}

impl FrameBody {
    /// The bytes a frame takes in the queue: its encoded payload.
    pub(crate) fn queued_bytes(&self) -> usize {
        let encoded = match self {
            Self::Event { record, .. } => serde_json::to_vec(record),
            Self::Baseline { items, .. } => serde_json::to_vec(items),
            Self::OpenText { text, .. } => serde_json::to_vec(text),
            Self::TextAddition { text, .. } => serde_json::to_vec(text),
            Self::WaitingListChanged => return b"waitingListChanged".len(),
            Self::End(_) => return 0,
        };
        encoded.map_or(usize::MAX, |encoded| encoded.len())
    }
}

#[derive(Default)]
struct QueueState {
    frames: VecDeque<FrameBody>,
    queued_bytes: usize,
    ended: bool,
}

/// The frames a reader has not taken yet, bounded by its byte budget.
pub(crate) struct FollowQueue {
    state: Mutex<QueueState>,
    ready: Notify,
    max_bytes: usize,
}

impl FollowQueue {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            state: Mutex::default(),
            ready: Notify::new(),
            max_bytes,
        }
    }

    /// Queues a frame; past the byte budget the reader is cut off instead. Returns whether the
    /// queue still takes frames.
    pub(crate) fn push(&self, frame: FrameBody) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.ended {
            return false;
        }
        let bytes = frame.queued_bytes();
        let frame = match frame {
            FrameBody::End(_) => frame,
            _ if state.queued_bytes.saturating_add(bytes) > self.max_bytes => {
                FrameBody::End(StreamEnding::CancelledOrTimedOut)
            }
            _ => {
                state.queued_bytes += bytes;
                frame
            }
        };
        state.ended = matches!(frame, FrameBody::End(_));
        state.frames.push_back(frame);
        drop(state);
        self.ready.notify_one();
        !self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ended
    }

    /// The next frame, waiting for one.
    pub(crate) async fn pop(&self) -> FrameBody {
        loop {
            let notified = self.ready.notified();
            {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(frame) = state.frames.pop_front() {
                    state.queued_bytes = state.queued_bytes.saturating_sub(frame.queued_bytes());
                    return frame;
                }
            }
            notified.await;
        }
    }
}
