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

/// Room kept for the largest continuation cursor and the page's own JSON
/// punctuation, beyond the listed sessions.
const PAGE_FRAME_BYTES: usize = 256;

impl EndedSessionsPage {
    /// The page answering one question: `candidates` are the stored endings
    /// in walk order, already cut to the asked limit, and `more_stored` says
    /// whether the store holds another after them. Sessions are taken in
    /// order while the page's encoded JSON stays within `budget_bytes`; at
    /// least one is always taken. Whenever a session is left out, `next`
    /// names the last one included, so the walk always moves forward.
    #[must_use]
    pub fn within_budget(
        candidates: Vec<EndedSession>,
        more_stored: bool,
        budget_bytes: usize,
    ) -> Self {
        let candidate_count = candidates.len();
        let mut used = PAGE_FRAME_BYTES;
        let mut sessions = Vec::with_capacity(candidate_count);
        for session in candidates {
            // One byte for the separating comma.
            let encoded = serde_json::to_vec(&session).map_or(usize::MAX, |bytes| bytes.len() + 1);
            if !sessions.is_empty() && used.saturating_add(encoded) > budget_bytes {
                break;
            }
            used = used.saturating_add(encoded);
            sessions.push(session);
        }
        let truncated = sessions.len() < candidate_count;
        let next = match sessions.last() {
            Some(last) if truncated || more_stored => {
                let SessionSettlement::Ended { time, .. } = &last.settlement;
                Some(EndedSessionsCursor {
                    since: time.clone(),
                    after: last.central_session_id.clone(),
                })
            }
            Some(_) | None => None,
        };
        Self { sessions, next }
    }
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
