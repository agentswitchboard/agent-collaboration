#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Bounded values on the schedule wire, checked where they are decoded: the run timeout, the
//! page size, which try a run is on, and a run's failure summary.
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// Maximum serialized schedule list answer size.
pub const MAX_SCHEDULE_LIST_PAGE_BYTES: usize = 512 * 1024;
/// Maximum serialized run list answer size.
pub const MAX_RUN_LIST_PAGE_BYTES: usize = 512 * 1024;

/// A schedule wire value outside its stated bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{field} {requirement}")]
pub struct ScheduleWireValueError {
    pub field: &'static str,
    pub requirement: &'static str,
}

/// How long a run may take once its turn is accepted: 1 second to 7 days, one hour when
/// unstated. Frozen onto each run when it is recorded.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct RunTimeoutSeconds(u32);

impl RunTimeoutSeconds {
    /// One hour, today's default on the Mac.
    pub const DEFAULT: Self = Self(3_600);
    /// Seven days.
    pub const MAX_SECONDS: u32 = 604_800;

    pub fn new(seconds: u32) -> Result<Self, ScheduleWireValueError> {
        if (1..=Self::MAX_SECONDS).contains(&seconds) {
            Ok(Self(seconds))
        } else {
            Err(ScheduleWireValueError {
                field: "runTimeoutSeconds",
                requirement: "must be between 1 and 604800",
            })
        }
    }

    #[must_use]
    pub fn seconds(self) -> u32 {
        self.0
    }
}

impl Default for RunTimeoutSeconds {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl TryFrom<u32> for RunTimeoutSeconds {
    type Error = ScheduleWireValueError;
    fn try_from(seconds: u32) -> Result<Self, Self::Error> {
        Self::new(seconds)
    }
}

impl From<RunTimeoutSeconds> for u32 {
    fn from(value: RunTimeoutSeconds) -> Self {
        value.0
    }
}

impl JsonSchema for RunTimeoutSeconds {
    fn schema_name() -> Cow<'static, str> {
        "RunTimeoutSeconds".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "integer", "minimum": 1, "maximum": Self::MAX_SECONDS,
            "default": Self::DEFAULT.0,
            "description": "Seconds a run may take once its turn is accepted: 1 to 604800 (7 days), 3600 when unstated. A timed-out session is never stopped."
        })
    }
}

pub const DEFAULT_SCHEDULE_PAGE_LIMIT: u16 = 50;
pub const MAX_SCHEDULE_PAGE_LIMIT: u16 = 100;

/// How many schedules or runs one page holds: 1 to 100, 50 when unstated.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct SchedulePageLimit(u16);

impl SchedulePageLimit {
    pub fn new(limit: u16) -> Result<Self, ScheduleWireValueError> {
        if (1..=MAX_SCHEDULE_PAGE_LIMIT).contains(&limit) {
            Ok(Self(limit))
        } else {
            Err(ScheduleWireValueError {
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

impl Default for SchedulePageLimit {
    fn default() -> Self {
        Self(DEFAULT_SCHEDULE_PAGE_LIMIT)
    }
}

impl TryFrom<u16> for SchedulePageLimit {
    type Error = ScheduleWireValueError;
    fn try_from(limit: u16) -> Result<Self, Self::Error> {
        Self::new(limit)
    }
}

impl From<SchedulePageLimit> for u16 {
    fn from(value: SchedulePageLimit) -> Self {
        value.0
    }
}

impl JsonSchema for SchedulePageLimit {
    fn schema_name() -> Cow<'static, str> {
        "SchedulePageLimit".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "integer", "minimum": 1, "maximum": MAX_SCHEDULE_PAGE_LIMIT,
            "default": DEFAULT_SCHEDULE_PAGE_LIMIT
        })
    }
}

/// Which try at starting a run this is: 0 at its first try, then 1 to 3 at the three five-minute
/// marks after it (owner, 19 November: "Fifteen minutes in all"). Also counts retries used.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct StartAttempt(u8);

impl StartAttempt {
    /// The first try, at the run's own mark or when a late run was recorded.
    pub const AT_MARK: Self = Self(0);
    /// The last of the three retries.
    pub const LAST: Self = Self(3);

    pub fn new(value: u8) -> Result<Self, ScheduleWireValueError> {
        if value <= Self::LAST.0 {
            Ok(Self(value))
        } else {
            Err(ScheduleWireValueError {
                field: "attempt",
                requirement: "must be between 0 and 3",
            })
        }
    }

    #[must_use]
    pub fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for StartAttempt {
    type Error = ScheduleWireValueError;
    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<StartAttempt> for u8 {
    fn from(value: StartAttempt) -> Self {
        value.0
    }
}

impl JsonSchema for StartAttempt {
    fn schema_name() -> Cow<'static, str> {
        "StartAttempt".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "integer", "minimum": 0, "maximum": Self::LAST.0,
            "description": "0 is the try at the run's mark; 1 to 3 are the retries at the next three 5-minute marks."
        })
    }
}

/// What the Router reported when a run's turn failed: 1 to 4096 UTF-8 bytes, refused rather
/// than cut when longer, with no control characters other than newline and tab.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RunFailureSummary(String);

impl RunFailureSummary {
    pub const MAX_BYTES: usize = 4_096;

    pub fn new(value: String) -> Result<Self, ScheduleWireValueError> {
        let controls = value
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'));
        if value.is_empty() || value.len() > Self::MAX_BYTES || controls {
            return Err(ScheduleWireValueError {
                field: "failureSummary",
                requirement: "must be 1 to 4096 bytes with no control characters but newline and tab",
            });
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RunFailureSummary {
    type Error = ScheduleWireValueError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<RunFailureSummary> for String {
    fn from(value: RunFailureSummary) -> Self {
        value.0
    }
}

impl JsonSchema for RunFailureSummary {
    fn schema_name() -> Cow<'static, str> {
        "RunFailureSummary".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string", "minLength": 1, "maxLength": Self::MAX_BYTES,
            "x-maxUtf8Bytes": Self::MAX_BYTES
        })
    }
}
