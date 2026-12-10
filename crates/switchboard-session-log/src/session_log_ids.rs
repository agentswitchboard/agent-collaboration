//! UUIDv7 row and event ids minted from times the caller took from the one injected clock.

use std::sync::{Mutex, PoisonError};

use uuid::{ContextV7, Timestamp, Uuid};

use crate::SessionLogStoreError;

/// Mints time-ordered UUIDv7 ids. It never reads a clock; every id is minted at a time the
/// writer took from the injected clock and passed in.
pub struct SessionLogIdMint {
    context: Mutex<ContextV7>,
}

impl Default for SessionLogIdMint {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionLogIdMint {
    #[must_use]
    pub fn new() -> Self {
        Self {
            context: Mutex::new(ContextV7::new()),
        }
    }

    /// A fresh UUIDv7 at `at_ms` UTC Unix milliseconds; ids minted at one time still sort
    /// in minting order.
    #[must_use]
    pub fn mint(&self, at_ms: i64) -> Uuid {
        let at_ms = u64::try_from(at_ms).unwrap_or(0);
        let context = self.context.lock().unwrap_or_else(PoisonError::into_inner);
        let timestamp = Timestamp::from_unix(
            &*context,
            at_ms / 1_000,
            u32::try_from((at_ms % 1_000) * 1_000_000).unwrap_or(0),
        );
        Uuid::new_v7(timestamp)
    }

    #[must_use]
    pub fn mint_text(&self, at_ms: i64) -> String {
        self.mint(at_ms).hyphenated().to_string()
    }
}

/// The id of one saved event, minted before its save so an uncertain commit can be matched
/// exactly (R48).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SessionLogEventId(String);

impl SessionLogEventId {
    #[must_use]
    pub fn mint(ids: &SessionLogIdMint, at_ms: i64) -> Self {
        Self(ids.mint_text(at_ms))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// An event id read back from the log; anything but a hyphenated UUIDv7 is refused.
    pub(crate) fn from_stored(value: String) -> Result<Self, SessionLogStoreError> {
        stored_uuid_v7(value, "event_id").map(Self)
    }
}

/// One history of one session: the space its event numbers live in.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SessionLogHistoryId(String);

impl SessionLogHistoryId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// A history id read back from the log; anything but a hyphenated UUIDv7 is refused.
    pub(crate) fn from_stored(value: String) -> Result<Self, SessionLogStoreError> {
        stored_uuid_v7(value, "history_id").map(Self)
    }

    /// A history id a reader named, if it is text this log could have minted. Whether the
    /// log holds that history is a separate question.
    #[must_use]
    pub fn from_wire(value: &str) -> Option<Self> {
        stored_uuid_v7(value.to_owned(), "history_id")
            .ok()
            .map(Self)
    }

    /// A history id minted by this log for a new history.
    pub(crate) fn minted(value: String) -> Self {
        Self(value)
    }
}

/// Checks a stored id is exactly the hyphenated UUIDv7 text this log mints: version 7, the
/// RFC 4122 variant, and lowercase hyphenated spelling.
fn stored_uuid_v7(value: String, column: &'static str) -> Result<String, SessionLogStoreError> {
    match Uuid::try_parse(&value) {
        Ok(uuid)
            if uuid.get_version() == Some(uuid::Version::SortRand)
                && uuid.get_variant() == uuid::Variant::RFC4122
                && uuid.hyphenated().to_string() == value =>
        {
            Ok(value)
        }
        Ok(_) | Err(_) => Err(SessionLogStoreError::InvalidRow(column)),
    }
}

/// The Router's local address of a session, as the log keys it.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SessionLogKey(String);

impl SessionLogKey {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The key of a hub session's log: its endpoint's service id and endpoint id, then the
    /// agent's session id. This is the one place the form is written; neither id of the
    /// endpoint holds a `/`, so the session id is everything after the second one.
    #[must_use]
    pub fn for_hub_session(service_id: &str, endpoint_id: &str, session_id: &str) -> Self {
        Self(format!("{service_id}/{endpoint_id}/{session_id}"))
    }

    /// The service id, endpoint id and agent session id this key names, when it is a hub
    /// session's key.
    #[must_use]
    pub fn hub_session(&self) -> Option<(&str, &str, &str)> {
        let (service_id, rest) = self.0.split_once('/')?;
        let (endpoint_id, session_id) = rest.split_once('/')?;
        (!service_id.is_empty() && !endpoint_id.is_empty() && !session_id.is_empty()).then_some((
            service_id,
            endpoint_id,
            session_id,
        ))
    }
}

#[cfg(test)]
#[path = "session_log_ids_test.rs"]
mod tests;
