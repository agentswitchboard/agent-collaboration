//! Page: a bounded slice of a session's saved items, all read as of one pinned event N.

use std::num::NonZeroU32;

use serde::{Deserialize, Deserializer, Serialize};
use switchboard_session_payloads::{Item, ItemId, ItemOrder, TurnId};
use workspace_ids::{HistoryId, PinId, SessionReadAddress};

use crate::object_reader::{deserialize_object, wire_enum, wire_object, wire_string_enum};
use crate::position_number::IssuedPosition;
use crate::read_contract_version::ReadContractVersion;
use crate::read_endings::SessionCallResponse;

wire_object! {
    /// One item a search returned: its history, stable id, fixed place, and the saved event
    /// whose body matched. Choosing the hit sends this whole reference, so the page around it
    /// can say whether the item changed since that revision.
    pub struct SearchHitRef {
        pub history_id: HistoryId,
        pub item_id: ItemId,
        pub place: ItemOrder,
        pub revision: IssuedPosition,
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
        #[serde(default, skip_serializing_if="Option::is_none")]
        pub side_lease_id: Option<workspace_ids::SideLeaseId>,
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

/// One page. Every item is its latest saved body at or before `as_of`; text still being
/// written is never merged in. The reader refuses a page that breaks [`PageBodyError`]'s rules.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageBody {
    pub pin_id: PinId,
    pub history_id: HistoryId,
    /// The pinned event N the page is read as of.
    pub as_of: IssuedPosition,
    /// Only a version two newest page reports the turn open at its pinned event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_turn_id: Option<TurnId>,
    /// Items in display order, oldest first: each at a fixed place strictly after the last.
    pub items: Vec<Item>,
    pub older: PageEdge,
    pub newer: PageEdge,
    /// Present only for a page around a search hit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit: Option<HitMatch>,
}

/// A page whose items or edges could not have been read as of one pin.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum PageBodyError {
    /// Each item has its own fixed place, and the page lists them oldest first.
    #[error(
        "page item {index} is at place {}, which does not follow the place before it",
        place.get()
    )]
    ItemPlaceNotIncreasing { index: usize, place: ItemOrder },
    /// An empty page says there is nothing in either direction (session-stream R53).
    #[error("an empty page must have both edges exhausted")]
    EmptyPageWithMore,
}

impl PageBody {
    /// Checks the rules a page read as of one pin always satisfies.
    ///
    /// # Errors
    ///
    /// Refuses a reused or out-of-order item place, and an empty page with an edge that has more.
    pub fn check(&self) -> Result<(), PageBodyError> {
        for (index, pair) in self.items.windows(2).enumerate() {
            if let [earlier, later] = pair
                && later.order <= earlier.order
            {
                return Err(PageBodyError::ItemPlaceNotIncreasing {
                    index: index + 1,
                    place: later.order,
                });
            }
        }
        if self.items.is_empty()
            && (self.older != PageEdge::Exhausted || self.newer != PageEdge::Exhausted)
        {
            return Err(PageBodyError::EmptyPageWithMore);
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for PageBody {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            pin_id: PinId,
            history_id: HistoryId,
            as_of: IssuedPosition,
            #[serde(default)]
            open_turn_id: Option<TurnId>,
            items: Vec<Item>,
            older: PageEdge,
            newer: PageEdge,
            #[serde(default)]
            hit: Option<HitMatch>,
        }

        let Wire {
            pin_id,
            history_id,
            as_of,
            open_turn_id,
            items,
            older,
            newer,
            hit,
        } = deserialize_object(deserializer)?;
        let page = Self {
            pin_id,
            history_id,
            as_of,
            open_turn_id,
            items,
            older,
            newer,
            hit,
        };
        page.check().map_err(serde::de::Error::custom)?;
        Ok(page)
    }
}

/// The reply to a page request.
pub type PageResponse = SessionCallResponse<PageBody>;
