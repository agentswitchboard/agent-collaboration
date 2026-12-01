//! A Router's question to central: which of my machine's sessions have ended
//! since a time (R15). Pages walk `(settled time, central id)` in order.

use crate::{SessionSettlement, SessionTime};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use workspace_ids::{CentralSessionId, SessionId};

pub const ENDED_SESSIONS_PAGE_LIMIT: u8 = 100;

named_wire_record! {
    /// `after` continues a page: sessions settled at `since` with a central id
    /// above it, then every session settled later. Without it the page starts
    /// at sessions settled at `since`.
    pub struct EndedSessionsSince as "EndedSessionsSince"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub since: SessionTime,
        #[serde(default)]
        pub after: Option<CentralSessionId>,
        #[serde(default)]
        pub limit: EndedSessionsPageLimit,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[serde(transparent)]
#[schemars(extend("minimum" = 1, "maximum" = 100))]
pub struct EndedSessionsPageLimit(u8);

impl EndedSessionsPageLimit {
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Default for EndedSessionsPageLimit {
    fn default() -> Self {
        Self(ENDED_SESSIONS_PAGE_LIMIT)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("an ended-sessions page limit must be between 1 and 100")]
pub struct InvalidEndedSessionsPageLimit;

impl TryFrom<u8> for EndedSessionsPageLimit {
    type Error = InvalidEndedSessionsPageLimit;

    fn try_from(limit: u8) -> Result<Self, Self::Error> {
        (1..=ENDED_SESSIONS_PAGE_LIMIT)
            .contains(&limit)
            .then_some(Self(limit))
            .ok_or(InvalidEndedSessionsPageLimit)
    }
}

impl<'de> Deserialize<'de> for EndedSessionsPageLimit {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        Self::try_from(u8::deserialize(decoder)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EndedSessionsPage {
    pub sessions: Vec<EndedSession>,
    /// Where the next page starts; `null` when the walk is complete.
    pub next: Option<EndedSessionsCursor>,
}

impl<'de> Deserialize<'de> for EndedSessionsPage {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        #[derive(Deserialize)]
        #[serde(
            remote = "EndedSessionsPage",
            rename_all = "camelCase",
            deny_unknown_fields
        )]
        struct PageFields {
            sessions: Vec<EndedSession>,
            #[serde(deserialize_with = "Option::deserialize")]
            next: Option<EndedSessionsCursor>,
        }
        PageFields::deserialize(crate::named_wire_record::NamedMap(decoder))
    }
}

named_wire_record! {
    pub struct EndedSession as "EndedSession"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub central_session_id: CentralSessionId,
        pub agent_session_id: SessionId,
        pub settlement: SessionSettlement,
    }
}

named_wire_record! {
    /// Send as the next request's `since` and `after`.
    pub struct EndedSessionsCursor as "EndedSessionsCursor"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub since: SessionTime,
        pub after: CentralSessionId,
    }
}
