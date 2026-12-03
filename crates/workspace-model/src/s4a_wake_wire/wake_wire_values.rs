#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Bounded values on the wake wire, checked where they are decoded.
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

pub const DEFAULT_WAKE_PAGE_LIMIT: u16 = 50;
pub const MAX_WAKE_PAGE_LIMIT: u16 = 100;
/// The encoded JSON a page of listed wakes may take, the separators between them included:
/// a page holds at most its limit and whatever fits, and continues with `nextAfterWakeId`. Half
/// of the machine link's 1 MiB outbound frame, leaving room for the reply around the page.
pub const MAX_WAKE_LIST_PAGE_BYTES: usize = 512 * 1024;
pub const DEFAULT_FIRST_FIRE_WAIT_SECONDS: u16 = 60;
/// Twenty-five minutes: a longer wait returns `timedOut` with a cursor to continue.
pub const MAX_FIRST_FIRE_WAIT_SECONDS: u16 = 1500;
pub const MAX_FIRST_FIRE_CURSOR_BYTES: usize = 128;

/// A wake wire value outside its stated bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{field} {requirement}")]
pub struct WakeWireValueError {
    pub field: &'static str,
    pub requirement: &'static str,
}

/// How many wakes or deliveries one page holds: 1 to 100, 50 when unstated.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct WakePageLimit(u16);

impl WakePageLimit {
    pub fn new(limit: u16) -> Result<Self, WakeWireValueError> {
        if (1..=MAX_WAKE_PAGE_LIMIT).contains(&limit) {
            Ok(Self(limit))
        } else {
            Err(WakeWireValueError {
                field: "limit",
                requirement: "must be between 1 and 100",
            })
        }
    }

    #[must_use]
    pub fn get(self) -> u16 {
        self.0
    }
}

impl Default for WakePageLimit {
    fn default() -> Self {
        Self(DEFAULT_WAKE_PAGE_LIMIT)
    }
}

impl TryFrom<u16> for WakePageLimit {
    type Error = WakeWireValueError;
    fn try_from(limit: u16) -> Result<Self, Self::Error> {
        Self::new(limit)
    }
}

impl From<WakePageLimit> for u16 {
    fn from(limit: WakePageLimit) -> Self {
        limit.0
    }
}

impl JsonSchema for WakePageLimit {
    fn schema_name() -> Cow<'static, str> {
        "WakePageLimit".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "integer", "minimum": 1, "maximum": MAX_WAKE_PAGE_LIMIT,
            "default": DEFAULT_WAKE_PAGE_LIMIT,
            "description": "Page size: 1 to 100, 50 when unstated."
        })
    }
}

/// How long one first-fire wait may hold: 1 to 1500 seconds, 60 when unstated.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct FirstFireWaitSeconds(u16);

impl FirstFireWaitSeconds {
    pub fn new(seconds: u16) -> Result<Self, WakeWireValueError> {
        if (1..=MAX_FIRST_FIRE_WAIT_SECONDS).contains(&seconds) {
            Ok(Self(seconds))
        } else {
            Err(WakeWireValueError {
                field: "timeoutSeconds",
                requirement: "must be between 1 and 1500",
            })
        }
    }

    #[must_use]
    pub fn get(self) -> u16 {
        self.0
    }
}

impl Default for FirstFireWaitSeconds {
    fn default() -> Self {
        Self(DEFAULT_FIRST_FIRE_WAIT_SECONDS)
    }
}

impl TryFrom<u16> for FirstFireWaitSeconds {
    type Error = WakeWireValueError;
    fn try_from(seconds: u16) -> Result<Self, Self::Error> {
        Self::new(seconds)
    }
}

impl From<FirstFireWaitSeconds> for u16 {
    fn from(seconds: FirstFireWaitSeconds) -> Self {
        seconds.0
    }
}

impl JsonSchema for FirstFireWaitSeconds {
    fn schema_name() -> Cow<'static, str> {
        "FirstFireWaitSeconds".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "integer", "minimum": 1, "maximum": MAX_FIRST_FIRE_WAIT_SECONDS,
            "default": DEFAULT_FIRST_FIRE_WAIT_SECONDS,
            "description": "Seconds to wait for the first fire: 1 to 1500, 60 when unstated."
        })
    }
}

/// Central's opaque position in one first-fire wait, returned by `timedOut` and sent back to
/// continue it: 1 to 128 ASCII letters, digits, `-` or `_`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct FirstFireCursor(String);

impl FirstFireCursor {
    pub fn new(cursor: String) -> Result<Self, WakeWireValueError> {
        let allowed = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
        if cursor.is_empty()
            || cursor.len() > MAX_FIRST_FIRE_CURSOR_BYTES
            || !cursor.bytes().all(allowed)
        {
            return Err(WakeWireValueError {
                field: "cursor",
                requirement: "must be 1 to 128 ASCII letters, digits, '-' or '_'",
            });
        }
        Ok(Self(cursor))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for FirstFireCursor {
    type Error = WakeWireValueError;
    fn try_from(cursor: String) -> Result<Self, Self::Error> {
        Self::new(cursor)
    }
}

impl From<FirstFireCursor> for String {
    fn from(cursor: FirstFireCursor) -> Self {
        cursor.0
    }
}

impl JsonSchema for FirstFireCursor {
    fn schema_name() -> Cow<'static, str> {
        "FirstFireCursor".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string", "minLength": 1, "maxLength": MAX_FIRST_FIRE_CURSOR_BYTES,
            "pattern": "^[A-Za-z0-9_-]+$",
            "description": "Opaque: send back the cursor a timedOut answer returned."
        })
    }
}
