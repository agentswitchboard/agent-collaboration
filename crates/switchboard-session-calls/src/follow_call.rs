//! Follow: saved events after a reader's place, then live ones, until the stream ends.

use std::num::NonZeroU32;

use switchboard_session_payloads::{BoundedText, Item, ItemId, PartId, SessionEventRecord, TurnId};
use workspace_ids::{HistoryId, SessionReadAddress};

use crate::frame_ordinal::FrameOrdinal;
use crate::object_reader::{wire_enum, wire_object};
use crate::position_number::IssuedPosition;
use crate::read_contract_version::ReadContractVersion;
use crate::read_endings::AuthorizedSessionEnding;
use crate::session_position::SessionPosition;

wire_enum! {
    /// Where a follow begins.
    pub enum FollowStart {
        /// Right after a page the reader holds: every saved event after the page's event N.
        /// The history is named so a history replaced at the same N is caught.
        AfterPage { history_id: HistoryId, as_of: IssuedPosition },
        /// Right after the last event the reader actually applied.
        AfterPosition { position: SessionPosition },
        /// A baseline view as of N (or as of the saved head when absent), then live.
        BaselineAsOf {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            as_of: Option<IssuedPosition>,
        },
    }
}

wire_object! {
    /// The caller's request to follow one session.
    pub struct FollowRequest {
        #[serde(default, skip_serializing_if="Option::is_none")]
        pub side_lease_id: Option<workspace_ids::SideLeaseId>,
        pub address: SessionReadAddress,
        pub start: FollowStart,
        /// The most encoded bytes the Router may queue for this reader before cutting it off.
        pub max_bytes: NonZeroU32,
        pub read_version: ReadContractVersion,
    }
}

wire_enum! {
    /// How a follow stream ended. `Refused` carries nothing about the session.
    pub enum FollowEnd {
        Refused,
        Ended {
            ending: AuthorizedSessionEnding,
            /// The last position the Router offered; a reader resumes from what it applied.
            last_position: Option<SessionPosition>,
        },
    }
}

wire_enum! {
    /// One frame of a follow stream. Frames are numbered from 1 within one follow call.
    pub enum FollowFrame {
        /// One saved event, at its exact position.
        Event {
            ordinal: FrameOrdinal,
            position: SessionPosition,
            record: SessionEventRecord,
        },
        /// The latest saved body of every item as of one event, sent once for a baseline start.
        Baseline {
            ordinal: FrameOrdinal,
            history_id: HistoryId,
            as_of: IssuedPosition,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            open_turn_id: Option<TurnId>,
            items: Vec<Item>,
        },
        /// The whole text so far of one open part, sent once when the reader joins.
        OpenText {
            ordinal: FrameOrdinal,
            item_id: ItemId,
            part_id: PartId,
            part_revision: u32,
            text: BoundedText,
        },
        /// Text appended to an open part after its whole text was sent. Never saved as an event.
        TextAddition {
            ordinal: FrameOrdinal,
            item_id: ItemId,
            part_id: PartId,
            part_revision: u32,
            /// The UTF-8 byte offset in the part's text where `text` begins.
            from_byte: u32,
            text: String,
        },
        /// Re-read the waiting list. This live hint never advances the saved position.
        WaitingListChanged { ordinal: FrameOrdinal },
        /// The stream's last frame.
        End { ordinal: FrameOrdinal, end: FollowEnd },
    }
}
