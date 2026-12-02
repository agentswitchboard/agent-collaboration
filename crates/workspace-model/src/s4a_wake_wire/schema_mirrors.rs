#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! JSON Schema shapes for the automation types the wake wire carries as they are. Those types
//! own their serde form but publish no schema, so each mirror here states the same form, for
//! `#[schemars(with = ...)]` only; the wire tests serialize every domain variant beside its
//! mirror to hold the two together.
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::Serialize;

/// Schema of `WakeState`: where a wake is in its life.
#[derive(Serialize, JsonSchema)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[schemars(rename = "WakeState")]
pub enum WakeStateSchema {
    Active {},
    Paused {},
    Cancelled {},
    Finished { reason: FinishReasonSchema },
}

/// Schema of `FinishReason`: why a wake stopped on its own.
#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "FinishReason")]
pub enum FinishReasonSchema {
    /// A one-shot fired or finished, or a repeating wake has no occurrence before its end.
    Completed,
    /// The wake reached its exclusive end time.
    TimeLimit,
}

/// Schema of `ExpiryRule`: when a wake ends.
#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
#[schemars(rename = "WakeExpiry")]
pub enum ExpiryRuleSchema {
    /// One-shot only: the wake ends 24 hours after its due time. A repeating wake that names
    /// no end is refused with `expiryRequired`.
    None,
    /// The exclusive end instant: after the start, and at most 7 days after creation for a
    /// repeating wake or 24 hours after the due time for a one-shot.
    At { at: DateTime<Utc> },
    /// The end, this many seconds after creation, under the same limits as `at`.
    After { seconds: u32 },
}
