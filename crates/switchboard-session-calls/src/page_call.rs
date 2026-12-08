//! Page: a bounded slice of a session's saved items, all read as of one pinned event N.

use std::num::NonZeroU32;

use switchboard_session_payloads::{Item, ItemId, ItemOrder};
use workspace_ids::{HistoryId, PinId, SessionReadAddress};

use crate::object_reader::{wire_enum, wire_object, wire_string_enum};
use crate::position_number::IssuedPosition;
use crate::read_contract_version::ReadContractVersion;
use crate::read_endings::SessionCallResponse;

wire_object! {
    /// One item a search returned: its history, stable id and fixed place.
    pub struct SearchHitRef {
        pub history_id: HistoryId,
        pub item_id: ItemId,
        pub place: ItemOrder,
    }
}

wire_enum! {
    /// Which slice to read. `Newest` and `Around` take a fresh pin; the others continue one.
    pub enum PageSelector {
        /// The newest items as of a fresh cut. Not the complete history.
        Newest,
        /// Items strictly older than an exclusive place, under an existing pin.
        OlderThan { pin_id: PinId, before: ItemOrder },
        /// Items strictly newer than an exclusive place, up to the pin's event, under an existing pin.
        NewerThan { pin_id: PinId, after: ItemOrder },
        /// The hit's item first, then its nearest older and newer neighbours, as of a fresh cut.
        Around { target: SearchHitRef },
    }
}

wire_object! {
    /// The caller's request for one page.
    pub struct PageRequest {
        pub address: SessionReadAddress,
        pub selector: PageSelector,
        /// The most items the page may hold.
        pub limit: NonZeroU32,
        /// The most encoded bytes the reply may take.
        pub max_bytes: NonZeroU32,
        pub read_version: ReadContractVersion,
    }
}

wire_enum! {
    /// What lies past one edge of a page, under the same pin.
    pub enum PageEdge {
        /// Nothing further in this direction as of the pin's event.
        Exhausted,
        /// More items; continue from this exclusive place.
        More { from: ItemOrder },
    }
}

wire_string_enum! {
    /// For a page around a search hit: whether the hit's item changed since the search.
    pub enum HitMatch {
        Unchanged,
        Changed,
    }
}

wire_object! {
    /// One page. Every item is its latest saved body at or before `as_of`; text still being
    /// written is never merged in. A page is empty only when both edges are exhausted.
    pub struct PageBody {
        pub pin_id: PinId,
        pub history_id: HistoryId,
        /// The pinned event N the page is read as of.
        pub as_of: IssuedPosition,
        /// Items in display order, oldest first.
        pub items: Vec<Item>,
        pub older: PageEdge,
        pub newer: PageEdge,
        /// Present only for a page around a search hit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub hit: Option<HitMatch>,
    }
}

/// The reply to a page request.
pub type PageResponse = SessionCallResponse<PageBody>;
