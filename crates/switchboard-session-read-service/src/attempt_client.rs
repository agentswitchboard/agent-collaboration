//! A reader's side of its reads (R57, R59): which attempt's reply counts, and the position it
//! actually applied.
//!
//! A reply that answers a superseded attempt is ignored. A follow attempt whose stream stops
//! before its end frame is discarded past what the reader applied, and the next attempt
//! resumes after the last applied event, never after the last one offered. This proves the
//! in-process half; a dropped network link is the transport's to prove.

use switchboard_session_calls::{FollowEnd, FollowFrame, FollowStart, SessionPosition};
use switchboard_session_ports::FollowFrames;

/// One attempt of a read, numbered in the order the reader began them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AttemptTicket(u64);

/// The reader's attempts at one read; only the latest one's reply counts.
#[derive(Debug, Default)]
pub struct ReadAttempts {
    latest: u64,
}

impl ReadAttempts {
    /// Begins a new attempt; every earlier one is superseded.
    pub fn begin(&mut self) -> AttemptTicket {
        self.latest += 1;
        AttemptTicket(self.latest)
    }

    /// The reply, when it answers the latest attempt. A late reply to a superseded attempt is
    /// ignored.
    #[must_use]
    pub fn accept<Reply>(&self, ticket: AttemptTicket, reply: Reply) -> Option<Reply> {
        (ticket.0 == self.latest).then_some(reply)
    }
}

/// How one follow attempt finished for the reader.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FollowAttemptOutcome {
    /// The stream ended with its end frame.
    Ended(FollowEnd),
    /// The stream stopped before its end frame; whatever was not applied is discarded.
    Dropped,
}

/// A follower that remembers the last event it applied, across attempts.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FollowReader {
    applied: Option<SessionPosition>,
}

impl FollowReader {
    #[must_use]
    pub fn new(applied: Option<SessionPosition>) -> Self {
        Self { applied }
    }

    /// The last event this reader applied.
    #[must_use]
    pub fn applied(&self) -> Option<&SessionPosition> {
        self.applied.as_ref()
    }

    /// Where the next attempt starts: after the last applied event, or a fresh baseline.
    #[must_use]
    pub fn resume_start(&self) -> FollowStart {
        match &self.applied {
            Some(position) => FollowStart::AfterPosition {
                position: position.clone(),
            },
            None => FollowStart::BaselineAsOf { as_of: None },
        }
    }

    /// Reads one attempt's frames. `apply` returns whether the reader applied the frame; the
    /// applied position moves only for an applied event frame.
    pub async fn run<Frames: FollowFrames>(
        &mut self,
        frames: &mut Frames,
        mut apply: impl FnMut(&FollowFrame) -> bool,
    ) -> FollowAttemptOutcome {
        while let Some(frame) = frames.next_frame().await {
            if let FollowFrame::End { end, .. } = frame {
                return FollowAttemptOutcome::Ended(end);
            }
            if apply(&frame)
                && let FollowFrame::Event { position, .. } = &frame
            {
                self.applied = Some(position.clone());
            }
        }
        FollowAttemptOutcome::Dropped
    }
}
