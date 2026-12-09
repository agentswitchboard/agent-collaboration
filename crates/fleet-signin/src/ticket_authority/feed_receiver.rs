//! One subscriber's side of Central's ticket authority feed, shared by the Router (machine link)
//! and the daemon (person link, one per target machine).
//!
//! The receiver admits tickets only while `Ready`. It starts `Unavailable`; opening a sync
//! session moves it to the snapshot, then to the catch-up after the last chunk, then to `Ready`
//! only when Central's `RevocationSyncReady` names exactly the pushes applied. Every push must
//! carry the next `stream_seq`. A link loss, a refusal, a gap, a frame out of order or a value it
//! cannot hold sends it back to `Unavailable`, which fences every read until a new session is
//! ready. A frame from an earlier session is ignored.

use super::authority_table::{AuthorityTableError, TicketAuthorityTable};
use central_link_protocol::ticket_authority_feed::{
    AuthorityFloor, TicketAuthorityFeedFrame, TicketAuthorityRefusal,
};
use workspace_ids::TicketAuthoritySyncId;

enum FeedPhase {
    Unavailable,
    Snapshot {
        sync_id: TicketAuthoritySyncId,
        snapshot_seq: Option<u64>,
        next_chunk: u32,
        table: TicketAuthorityTable,
    },
    CatchUp {
        sync_id: TicketAuthoritySyncId,
        applied_stream_seq: u64,
        table: TicketAuthorityTable,
    },
    Ready {
        sync_id: TicketAuthoritySyncId,
        applied_stream_seq: u64,
        table: TicketAuthorityTable,
    },
}

/// Why the receiver dropped its session and needs a new one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FeedResyncCause {
    /// A push did not carry the next `stream_seq`, or `Ready` named a different count.
    StreamGap { expected: u64, received: u64 },
    /// A frame arrived in a phase that does not take it.
    OutOfOrder,
    /// A value the table cannot hold.
    Malformed(AuthorityTableError),
}

/// What one frame did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FeedReception {
    /// Applied. `changed` lists floors that moved; `keys_changed` whether the key set did;
    /// `became_ready` whether this frame completed the sync.
    Applied {
        changed: Vec<AuthorityFloor>,
        keys_changed: bool,
        became_ready: bool,
    },
    /// The frame belongs to another session; nothing changed.
    Stale,
    /// Central refused the session; the receiver is unavailable.
    Refused(TicketAuthorityRefusal),
    /// The receiver is unavailable and the link must be replaced to resync.
    Resync(FeedResyncCause),
}

/// The receiver's state, exposed for status and tests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FeedStatus {
    Unavailable,
    Syncing,
    Ready { applied_stream_seq: u64 },
}

/// One subscriber's feed state machine and the table it is building or serving.
pub struct TicketAuthorityFeed {
    phase: FeedPhase,
}

impl Default for TicketAuthorityFeed {
    fn default() -> Self {
        Self {
            phase: FeedPhase::Unavailable,
        }
    }
}

impl TicketAuthorityFeed {
    #[must_use]
    pub fn status(&self) -> FeedStatus {
        match &self.phase {
            FeedPhase::Unavailable => FeedStatus::Unavailable,
            FeedPhase::Snapshot { .. } | FeedPhase::CatchUp { .. } => FeedStatus::Syncing,
            FeedPhase::Ready {
                applied_stream_seq, ..
            } => FeedStatus::Ready {
                applied_stream_seq: *applied_stream_seq,
            },
        }
    }

    /// The applied authority, only while ready.
    #[must_use]
    pub fn ready_table(&self) -> Option<&TicketAuthorityTable> {
        match &self.phase {
            FeedPhase::Ready { table, .. } => Some(table),
            FeedPhase::Unavailable | FeedPhase::Snapshot { .. } | FeedPhase::CatchUp { .. } => None,
        }
    }

    /// The session the served table came from, only while ready. A read admitted under another
    /// session is not released, even when this session's floors are equal.
    #[must_use]
    pub fn ready_epoch(&self) -> Option<&TicketAuthoritySyncId> {
        match &self.phase {
            FeedPhase::Ready { sync_id, .. } => Some(sync_id),
            FeedPhase::Unavailable | FeedPhase::Snapshot { .. } | FeedPhase::CatchUp { .. } => None,
        }
    }

    /// A new session was opened on a fresh link: fenced until it is ready.
    pub fn begin(&mut self, sync_id: TicketAuthoritySyncId) {
        self.phase = FeedPhase::Snapshot {
            sync_id,
            snapshot_seq: None,
            next_chunk: 0,
            table: TicketAuthorityTable::default(),
        };
    }

    /// The link carrying the session ended or lost its authority.
    pub fn link_lost(&mut self) {
        self.phase = FeedPhase::Unavailable;
    }

    fn current_sync(&self) -> Option<&TicketAuthoritySyncId> {
        match &self.phase {
            FeedPhase::Unavailable => None,
            FeedPhase::Snapshot { sync_id, .. }
            | FeedPhase::CatchUp { sync_id, .. }
            | FeedPhase::Ready { sync_id, .. } => Some(sync_id),
        }
    }

    fn resync(&mut self, cause: FeedResyncCause) -> FeedReception {
        self.phase = FeedPhase::Unavailable;
        FeedReception::Resync(cause)
    }

    /// Applies one frame of the current session.
    pub fn receive(&mut self, frame: TicketAuthorityFeedFrame) -> FeedReception {
        if self.current_sync() != Some(frame.sync_id()) {
            return FeedReception::Stale;
        }
        let phase = std::mem::replace(&mut self.phase, FeedPhase::Unavailable);
        match (phase, frame) {
            (_, TicketAuthorityFeedFrame::Refused(refused)) => {
                FeedReception::Refused(refused.reason)
            }
            (
                FeedPhase::Snapshot {
                    sync_id,
                    snapshot_seq,
                    next_chunk,
                    mut table,
                },
                TicketAuthorityFeedFrame::SyncChunk(chunk),
            ) => {
                if chunk.chunk_index != next_chunk
                    || snapshot_seq.is_some_and(|seq| seq != chunk.snapshot_seq)
                    || (next_chunk > 0 && !chunk.ticket_keys.is_empty())
                {
                    return self.resync(FeedResyncCause::OutOfOrder);
                }
                // The key set is applied atomically; a malformed set drops the whole session, so
                // no `Ready` for it can make the receiver serve.
                if let Err(error) = table.apply_published_keys(&chunk.ticket_keys) {
                    return self.resync(FeedResyncCause::Malformed(error));
                }
                for floor in &chunk.floors {
                    table.apply_floor(floor);
                }
                self.phase = if chunk.is_last_chunk {
                    FeedPhase::CatchUp {
                        sync_id,
                        applied_stream_seq: 0,
                        table,
                    }
                } else {
                    FeedPhase::Snapshot {
                        sync_id,
                        snapshot_seq: Some(chunk.snapshot_seq),
                        next_chunk: next_chunk.saturating_add(1),
                        table,
                    }
                };
                FeedReception::Applied {
                    changed: Vec::new(),
                    keys_changed: !chunk.ticket_keys.is_empty(),
                    became_ready: false,
                }
            }
            (
                FeedPhase::CatchUp {
                    sync_id,
                    applied_stream_seq,
                    table,
                },
                TicketAuthorityFeedFrame::Push(push),
            ) => self.push(sync_id, applied_stream_seq, table, &push, false),
            (
                FeedPhase::Ready {
                    sync_id,
                    applied_stream_seq,
                    table,
                },
                TicketAuthorityFeedFrame::Push(push),
            ) => self.push(sync_id, applied_stream_seq, table, &push, true),
            (
                FeedPhase::CatchUp {
                    sync_id,
                    applied_stream_seq,
                    table,
                },
                TicketAuthorityFeedFrame::Ready(ready),
            ) => {
                if ready.last_stream_seq != applied_stream_seq {
                    return self.resync(FeedResyncCause::StreamGap {
                        expected: applied_stream_seq,
                        received: ready.last_stream_seq,
                    });
                }
                self.phase = FeedPhase::Ready {
                    sync_id,
                    applied_stream_seq,
                    table,
                };
                FeedReception::Applied {
                    changed: Vec::new(),
                    keys_changed: false,
                    became_ready: true,
                }
            }
            (_, _) => self.resync(FeedResyncCause::OutOfOrder),
        }
    }

    fn push(
        &mut self,
        sync_id: TicketAuthoritySyncId,
        applied_stream_seq: u64,
        mut table: TicketAuthorityTable,
        push: &central_link_protocol::ticket_authority_feed::RevocationPush,
        ready: bool,
    ) -> FeedReception {
        let expected = applied_stream_seq.saturating_add(1);
        if push.stream_seq != expected {
            return self.resync(FeedResyncCause::StreamGap {
                expected,
                received: push.stream_seq,
            });
        }
        let keys_before = table.key_changes();
        let changed = match table.apply_delta(&push.delta) {
            Ok(changed) => changed,
            Err(error) => return self.resync(FeedResyncCause::Malformed(error)),
        };
        let keys_changed = table.key_changes() != keys_before;
        self.phase = if ready {
            FeedPhase::Ready {
                sync_id,
                applied_stream_seq: expected,
                table,
            }
        } else {
            FeedPhase::CatchUp {
                sync_id,
                applied_stream_seq: expected,
                table,
            }
        };
        FeedReception::Applied {
            changed: changed.into_iter().collect(),
            keys_changed,
            became_ready: false,
        }
    }
}

#[cfg(test)]
#[path = "feed_receiver_test.rs"]
mod tests;
