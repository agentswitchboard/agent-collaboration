//! Reminder timing and first-fire state are separate from native delivery outcomes.
use crate::{ChangeId, DeliveryId, OccurrenceId, TimingError, TimingRule, WakeupId};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(from = "ExpiryRuleWire", into = "ExpiryRuleWire")]
pub enum ExpiryRule {
    None,
    At { at: DateTime<Utc> },
    After { seconds: u32 },
}

/// `ExpiryRule` on the wire. serde lets an internally tagged unit variant carry any extra
/// field, so `none` is an empty struct variant here and every unknown field is refused.
#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum ExpiryRuleWire {
    None {},
    At { at: DateTime<Utc> },
    After { seconds: u32 },
}

impl From<ExpiryRuleWire> for ExpiryRule {
    fn from(wire: ExpiryRuleWire) -> Self {
        match wire {
            ExpiryRuleWire::None {} => Self::None,
            ExpiryRuleWire::At { at } => Self::At { at },
            ExpiryRuleWire::After { seconds } => Self::After { seconds },
        }
    }
}

impl From<ExpiryRule> for ExpiryRuleWire {
    fn from(rule: ExpiryRule) -> Self {
        match rule {
            ExpiryRule::None => Self::None {},
            ExpiryRule::At { at } => Self::At { at },
            ExpiryRule::After { seconds } => Self::After { seconds },
        }
    }
}
impl ExpiryRule {
    pub fn resolve(&self, anchor: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, TimingError> {
        match self {
            Self::None => Ok(None),
            Self::At { at } => Ok(Some(*at)),
            Self::After { seconds } => {
                if !(1..=31_536_000).contains(seconds) {
                    return Err(TimingError::InvalidDuration);
                }
                anchor
                    .checked_add_signed(Duration::seconds(i64::from(*seconds)))
                    .map(Some)
                    .ok_or(TimingError::OutOfRange)
            }
        }
    }
}
/// Why a wake stopped on its own: it ran out of occurrences, or reached its end time.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FinishReason {
    /// A one-shot fired, finished without firing, or a repeating wake has no occurrence
    /// before its end time.
    Completed,
    /// The wake reached its exclusive end time.
    TimeLimit,
}

/// Where a wake is in its life; a finished wake names why it finished.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(from = "WakeStateWire", into = "WakeStateWire")]
pub enum WakeState {
    Active,
    Paused,
    Cancelled,
    Finished { reason: FinishReason },
}

/// `WakeState` on the wire. serde lets an internally tagged unit variant carry any extra
/// field, so each variant is a struct variant here and every unknown field is refused.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum WakeStateWire {
    Active {},
    Paused {},
    Cancelled {},
    Finished { reason: FinishReason },
}

impl From<WakeStateWire> for WakeState {
    fn from(wire: WakeStateWire) -> Self {
        match wire {
            WakeStateWire::Active {} => Self::Active,
            WakeStateWire::Paused {} => Self::Paused,
            WakeStateWire::Cancelled {} => Self::Cancelled,
            WakeStateWire::Finished { reason } => Self::Finished { reason },
        }
    }
}

impl From<WakeState> for WakeStateWire {
    fn from(state: WakeState) -> Self {
        match state {
            WakeState::Active => Self::Active {},
            WakeState::Paused => Self::Paused {},
            WakeState::Cancelled => Self::Cancelled {},
            WakeState::Finished { reason } => Self::Finished { reason },
        }
    }
}

impl WakeState {
    /// Active and paused wakes hold their target session's one wake slot.
    #[must_use]
    pub fn holds_slot(&self) -> bool {
        match self {
            Self::Active | Self::Paused => true,
            Self::Cancelled | Self::Finished { .. } => false,
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FirstFire {
    pub wakeup_id: WakeupId,
    pub occurrence_id: OccurrenceId,
    pub due_at_ms: i64,
    pub fired_at_ms: i64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeDefinition<TMessage, TCreator> {
    pub wakeup_id: WakeupId,
    pub change_id: ChangeId,
    pub created_by: TCreator,
    pub message: TMessage,
    pub timing: TimingRule,
    pub anchor_at_ms: i64,
    pub expires_at_ms: Option<i64>,
    pub created_at_ms: i64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WakeRecord<TMessage, TCreator> {
    pub definition: WakeDefinition<TMessage, TCreator>,
    pub state: WakeState,
    pub next_due_at_ms: Option<i64>,
    pub first_fire: Option<FirstFire>,
    pub pending_delivery_id: Option<DeliveryId>,
    pub latest_event_sequence: i64,
}

#[cfg(test)]
#[path = "wakeup_definition_test.rs"]
mod tests;

/// Adapters expose existing message fields without coupling the timing domain to JSON-RPC.
pub trait DurableMessage: Clone + Serialize {
    type Target: Serialize;
    type Content: Serialize;
    type Generation: Serialize;
    fn target(&self) -> &Self::Target;
    fn content(&self) -> &Self::Content;
    fn generation_guard(&self) -> Option<&Self::Generation>;
    fn delivery_mode(&self) -> &'static str;
}
