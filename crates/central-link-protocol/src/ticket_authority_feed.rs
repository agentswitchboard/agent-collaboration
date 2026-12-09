//! Central's ticket authority feed (`sessions/DEL-23`, R58; `initiative/D92`).
//!
//! A Router (over its machine link) or a daemon (over a person link, once per target machine)
//! subscribes with [`SubscribeTicketAuthority`]. Central registers the subscriber's live wake
//! first, then sends a consistent snapshot as [`RevocationSyncChunk`]s, then every relevant
//! committed change after the snapshot up to its durable high-water mark as numbered
//! [`RevocationPush`]es, then [`RevocationSyncReady`], then the live suffix. `stream_seq` counts
//! only the pushes this subscriber receives, starting at 1, so an unrelated change never makes a
//! gap and any real gap is detected.
//!
//! A receiver applies values as floors: each fence only moves forward, so replaying a change
//! the snapshot already reflects changes nothing.

use crate::person_link_rpc::person_wire_codec::{person_wire_record, person_wire_union};
use workspace_ids::{MachineId, PersonId, TicketAuthoritySyncId, TicketSigningKeyId, WorkspaceId};

/// Most authority floors one snapshot chunk carries.
pub const MAX_AUTHORITY_FLOORS_PER_CHUNK: usize = 512;
/// Most ticket signing keys one snapshot publishes (staged, active and grace together).
pub const MAX_PUBLISHED_TICKET_KEYS: usize = 8;

person_wire_record! {
    /// Opens one sync session for the tickets one machine verifies. On a machine link the
    /// target must be that machine; on a person link it is the machine the person reads.
    pub struct SubscribeTicketAuthority {
        pub sync_id: TicketAuthoritySyncId,
        pub target_machine_id: MachineId,
    }
}

person_wire_union! {
    tag = "kind";
    /// Why Central will not open a sync session.
    pub enum TicketAuthorityRefusal {
        /// The subscriber may not verify tickets for that machine.
        NotPermitted {},
        /// Central cannot serve the feed now; the subscriber stays fenced and may retry.
        Unavailable {},
    }
}

/// A published key's lifecycle state. Retired and revoked keys are never published.
#[derive(
    Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum PublishedKeyState {
    Staged,
    Active,
    Grace,
}

person_wire_record! {
    /// One ML-DSA-65 ticket signing key, as Central derived it from its sealed seed.
    pub struct PublishedTicketKey {
        pub kid: TicketSigningKeyId,
        pub lifecycle: PublishedKeyState,
        /// The raw 1,952-byte FIPS 204 public key, canonical unpadded base64url.
        pub public_key: String,
    }
}

person_wire_union! {
    tag = "kind";
    /// One authority value a ticket is checked against.
    pub enum AuthorityFloor {
        /// The organization's Sign-in revision; `admits` is false once it stops or is deleted.
        Organization { revision: i64, admits: bool },
        /// A person's Sign-in revision; `admits` is false once they are inactive.
        Person {
            person_id: PersonId,
            revision: i64,
            admits: bool,
        },
        /// A person's authority in one workspace; `reads_sessions` is whether their membership
        /// grants `ReadSessions` now.
        Membership {
            person_id: PersonId,
            workspace_id: WorkspaceId,
            workspace_auth_epoch: u64,
            reads_sessions: bool,
        },
        /// The target machine's allowance into one workspace.
        Allowance {
            workspace_id: WorkspaceId,
            allowance_generation: u64,
            active: bool,
        },
    }
}

person_wire_union! {
    tag = "kind";
    /// One committed change a subscriber applies after the snapshot.
    pub enum AuthorityDelta {
        Floor { floor: AuthorityFloor },
        TicketKeyStaged {
            kid: TicketSigningKeyId,
            public_key: String,
        },
        TicketKeyActivated { kid: TicketSigningKeyId },
        TicketKeyGraced { kid: TicketSigningKeyId },
        TicketKeyRetired { kid: TicketSigningKeyId },
        TicketKeyRevoked { kid: TicketSigningKeyId },
    }
}

person_wire_record! {
    /// Central did not open the sync session.
    pub struct TicketAuthorityRefused {
        pub sync_id: TicketAuthoritySyncId,
        pub reason: TicketAuthorityRefusal,
    }
}

person_wire_record! {
    /// One page of the consistent snapshot taken at `snapshot_seq`. Keys ride the first page.
    pub struct RevocationSyncChunk {
        pub sync_id: TicketAuthoritySyncId,
        pub snapshot_seq: u64,
        pub chunk_index: u32,
        pub is_last_chunk: bool,
        pub ticket_keys: Vec<PublishedTicketKey>,
        pub floors: Vec<AuthorityFloor>,
    }
}

person_wire_record! {
    /// The next relevant committed change, numbered for this session from 1.
    pub struct RevocationPush {
        pub sync_id: TicketAuthoritySyncId,
        pub stream_seq: u64,
        pub delta: AuthorityDelta,
    }
}

person_wire_record! {
    /// Every relevant change through `ready_durable_seq` has been sent; `last_stream_seq` is the
    /// last push number of the catch-up (0 when there was none).
    pub struct RevocationSyncReady {
        pub sync_id: TicketAuthoritySyncId,
        pub last_stream_seq: u64,
        pub ready_durable_seq: u64,
    }
}

/// One frame of a sync session, as its subscriber receives it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TicketAuthorityFeedFrame {
    Refused(TicketAuthorityRefused),
    SyncChunk(RevocationSyncChunk),
    Push(RevocationPush),
    Ready(RevocationSyncReady),
}

impl TicketAuthorityFeedFrame {
    /// The sync session the frame belongs to.
    #[must_use]
    pub fn sync_id(&self) -> &TicketAuthoritySyncId {
        match self {
            Self::Refused(frame) => &frame.sync_id,
            Self::SyncChunk(frame) => &frame.sync_id,
            Self::Push(frame) => &frame.sync_id,
            Self::Ready(frame) => &frame.sync_id,
        }
    }

    /// The link frame that carries it to the subscriber.
    #[must_use]
    pub fn into_data_frame(self) -> crate::DataFrame {
        match self {
            Self::Refused(frame) => crate::DataFrame::TicketAuthorityRefused(frame),
            Self::SyncChunk(frame) => crate::DataFrame::RevocationSyncChunk(frame),
            Self::Push(frame) => crate::DataFrame::RevocationPush(frame),
            Self::Ready(frame) => crate::DataFrame::RevocationSyncReady(frame),
        }
    }

    /// The feed frame a link frame carries, or the frame back when it carries none.
    ///
    /// # Errors
    ///
    /// Returns `frame` unchanged when it is not one of the four feed frames.
    pub fn from_data_frame(frame: crate::DataFrame) -> Result<Self, crate::DataFrame> {
        match frame {
            crate::DataFrame::TicketAuthorityRefused(frame) => Ok(Self::Refused(frame)),
            crate::DataFrame::RevocationSyncChunk(frame) => Ok(Self::SyncChunk(frame)),
            crate::DataFrame::RevocationPush(frame) => Ok(Self::Push(frame)),
            crate::DataFrame::RevocationSyncReady(frame) => Ok(Self::Ready(frame)),
            other => Err(other),
        }
    }
}

#[cfg(test)]
#[path = "ticket_authority_feed_test.rs"]
mod tests;
