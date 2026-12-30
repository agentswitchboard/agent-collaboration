//! Search: bounded hits across every session on one machine the caller may read.

use std::{borrow::Cow, num::NonZeroU32};

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use switchboard_session_payloads::BoundedText;
use workspace_ids::{MachineId, SearchResultId, SessionReadAddress};

use crate::object_reader::{wire_enum, wire_object, wire_string_enum};
use crate::page_call::SearchHitRef;
use crate::read_contract_version::ReadContractVersion;
use crate::read_endings::MachineReadEnding;

const SEARCH_WORDS_MAX_BYTES: usize = 4096;

/// The words a reader searches for: 1 to 4096 UTF-8 bytes without NUL.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SearchWords(String);

/// The search words constructor returns this for text it cannot send.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SearchWordsError {
    #[error("search words are empty")]
    Empty,
    #[error("search words exceed 4096 UTF-8 bytes")]
    TooLong,
    #[error("search words contain NUL")]
    Nul,
}

impl SearchWords {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SearchWords {
    type Error = SearchWordsError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty() {
            return Err(SearchWordsError::Empty);
        }
        if value.len() > SEARCH_WORDS_MAX_BYTES {
            return Err(SearchWordsError::TooLong);
        }
        if value.contains('\0') {
            return Err(SearchWordsError::Nul);
        }
        Ok(Self(value))
    }
}

impl std::str::FromStr for SearchWords {
    type Err = SearchWordsError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_from(value.to_owned())
    }
}

impl From<SearchWords> for String {
    fn from(value: SearchWords) -> Self {
        value.0
    }
}

impl JsonSchema for SearchWords {
    fn schema_name() -> Cow<'static, str> {
        "SearchWords".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "minLength": 1,
            "maxLength": SEARCH_WORDS_MAX_BYTES,
            "pattern": r"^[^\u0000]+$",
            "x-maxUtf8Bytes": SEARCH_WORDS_MAX_BYTES
        })
    }
}

wire_enum! {
    /// A new search, or the next page of a result set the Router still holds.
    pub enum SearchSelector {
        Words { words: SearchWords },
        Next { result_id: SearchResultId, from_hit: u32 },
    }
}

wire_object! {
    /// The caller's search over the sessions it may read on one machine.
    pub struct SearchRequest {
        #[serde(default, skip_serializing_if="Option::is_none")]
        pub side_lease_id: Option<workspace_ids::SideLeaseId>,
        pub machine_id: MachineId,
        pub selector: SearchSelector,
        /// The most hits this page may hold.
        pub limit: NonZeroU32,
        pub read_version: ReadContractVersion,
    }
}

wire_string_enum! {
    /// Which searched field of the item matched (session-stream R55, D31). A tool's output is
    /// never searched.
    pub enum SearchMatchedField {
        /// What the person typed.
        UserMessage,
        /// The agent's replies.
        AssistantText,
        /// What a tool was asked to do.
        ToolRequest,
    }
}

wire_object! {
    /// One hit: where it is, its revision (in `hit`), the field that matched and, when the
    /// caller may see it, a bounded snippet.
    pub struct SearchHit {
        pub address: SessionReadAddress,
        pub hit: SearchHitRef,
        pub matched_field: SearchMatchedField,
        pub snippet: Option<BoundedText>,
    }
}

wire_enum! {
    /// Whether the result set has more hits.
    pub enum SearchNext {
        Exhausted,
        More { from_hit: u32 },
    }
}

wire_object! {
    /// One page of a search result set.
    pub struct SearchBody {
        pub result_id: SearchResultId,
        pub hits: Vec<SearchHit>,
        pub next: SearchNext,
        /// The result set reached its hit cap; more hits matched than it holds.
        pub truncated: bool,
    }
}

wire_enum! {
    /// The reply to a search. Search spans sessions, so its endings name only the machine.
    pub enum SearchResponse {
        Ok { body: SearchBody },
        Ending { ending: MachineReadEnding },
    }
}
