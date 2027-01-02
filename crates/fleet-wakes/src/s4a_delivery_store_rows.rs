#![deny(clippy::wildcard_enum_match_arm)]
//! The stored form of one S4a wake delivery and its strict decoder. The delivery machine's
//! whole state is kept as JSON beside the columns that summarise it; a summary that
//! contradicts the state, or a saved message naming another wake, is corrupt.
use crate::s4a_delivery_machine::{DeliveryState, WakeDelivery};
use crate::s4a_handoff::{HandoffReceipt, HandoffRequest, PermanentFailure, TemporaryFailure};
use crate::s4a_store_values::{decode_json, encode_json, time};
use crate::s4a_wake_model::WakeCreator;
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use serde::{Deserialize, Serialize};
use workspace_model::s4a_wake_wire::{WakeDeliveryState, WakeDeliveryView};

/// The owner list needs neither a wake's text nor the full saved hand-off.
#[derive(sqlx::FromRow)]
pub(crate) struct StoredRetiredDelivery {
    pub(crate) delivery_id: String,
    pub(crate) wake_id: String,
    pub(crate) occurrence_id: String,
    pub(crate) covered_through_at: String,
    pub(crate) attempt_count: i64,
    pub(crate) state_json: String,
}

impl StoredRetiredDelivery {
    pub(crate) fn view(&self) -> Result<WakeDeliveryView, StoreFailure> {
        let damaged = || corrupt("automation_wake_deliveries.state_json");
        let state = decode_json::<StoredDeliveryState>(
            &self.state_json,
            "automation_wake_deliveries.state_json",
        )?
        .into_state();
        let DeliveryState::Retired { attempt, .. } = state else {
            return Err(damaged());
        };
        if i64::from(attempt) != self.attempt_count {
            return Err(corrupt("automation_wake_deliveries.attempt_count"));
        }
        Ok(WakeDeliveryView {
            delivery_id: self
                .delivery_id
                .clone()
                .try_into()
                .map_err(|_| corrupt("automation_wake_deliveries.delivery_id"))?,
            wake_id: self
                .wake_id
                .parse()
                .map_err(|_| corrupt("automation_wake_deliveries.wake_id"))?,
            occurrence_id: self
                .occurrence_id
                .clone()
                .try_into()
                .map_err(|_| corrupt("automation_wake_deliveries.occurrence_id"))?,
            covered_through_at: time(
                &self.covered_through_at,
                "automation_wake_deliveries.covered_through_at",
            )?,
            state: WakeDeliveryState::NotDelivered,
            failure_reason: state.wake_view().failure_reason(),
        })
    }
}

/// One delivery row as SQLite returns it.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct StoredWakeDelivery {
    pub(crate) delivery_id: String,
    pub(crate) wake_id: String,
    pub(crate) occurrence_id: String,
    pub(crate) mail_message_id: String,
    pub(crate) covered_through_at: String,
    pub(crate) state: String,
    pub(crate) attempt_count: i64,
    pub(crate) next_retry_at: Option<String>,
    pub(crate) state_json: String,
    pub(crate) handoff_json: String,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

/// A delivery as the service holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DeliveryRecord {
    pub(crate) delivery: WakeDelivery,
    pub(crate) covered_through_at: EngineTime,
    pub(crate) created_at: EngineTime,
    pub(crate) updated_at: EngineTime,
}

/// The delivery machine's state, stored whole. Mirrors [`DeliveryState`] field for field.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum StoredDeliveryState {
    Pending {
        next_attempt: u32,
    },
    Dispatching {
        attempt: u32,
        discard_on_failure: bool,
    },
    Retryable {
        attempt: u32,
        next_retry_at: EngineTime,
    },
    Accepted {
        receipt: HandoffReceipt,
    },
    Failed {
        reason: PermanentFailure,
    },
    Retired {
        attempt: u32,
        reason: TemporaryFailure,
    },
    Uncertain {
        attempt: u32,
        discard_on_failure: bool,
    },
    Discarded {
        possibly_delivered: bool,
    },
}

// Inherent conversions, not `From` impls: an impl on `DeliveryState` would tie the pure
// delivery machine to its stored form.
impl StoredDeliveryState {
    fn of(state: &DeliveryState) -> Self {
        match state {
            DeliveryState::Pending { next_attempt } => Self::Pending {
                next_attempt: *next_attempt,
            },
            DeliveryState::Dispatching {
                attempt,
                discard_on_failure,
            } => Self::Dispatching {
                attempt: *attempt,
                discard_on_failure: *discard_on_failure,
            },
            DeliveryState::Retryable {
                attempt,
                next_retry_at,
            } => Self::Retryable {
                attempt: *attempt,
                next_retry_at: *next_retry_at,
            },
            DeliveryState::Accepted { receipt } => Self::Accepted {
                receipt: receipt.clone(),
            },
            DeliveryState::Failed { reason } => Self::Failed { reason: *reason },
            DeliveryState::Retired { attempt, reason } => Self::Retired {
                attempt: *attempt,
                reason: *reason,
            },
            DeliveryState::Uncertain {
                attempt,
                discard_on_failure,
            } => Self::Uncertain {
                attempt: *attempt,
                discard_on_failure: *discard_on_failure,
            },
            DeliveryState::Discarded { possibly_delivered } => Self::Discarded {
                possibly_delivered: *possibly_delivered,
            },
        }
    }

    fn into_state(self) -> DeliveryState {
        match self {
            Self::Pending { next_attempt } => DeliveryState::Pending { next_attempt },
            Self::Dispatching {
                attempt,
                discard_on_failure,
            } => DeliveryState::Dispatching {
                attempt,
                discard_on_failure,
            },
            Self::Retryable {
                attempt,
                next_retry_at,
            } => DeliveryState::Retryable {
                attempt,
                next_retry_at,
            },
            Self::Accepted { receipt } => DeliveryState::Accepted { receipt },
            Self::Failed { reason } => DeliveryState::Failed { reason },
            Self::Retired { attempt, reason } => DeliveryState::Retired { attempt, reason },
            Self::Uncertain {
                attempt,
                discard_on_failure,
            } => DeliveryState::Uncertain {
                attempt,
                discard_on_failure,
            },
            Self::Discarded { possibly_delivered } => {
                DeliveryState::Discarded { possibly_delivered }
            }
        }
    }
}

/// The columns that summarise a delivery state: its tag, its attempt count and its retry time.
fn delivery_summary(state: &DeliveryState) -> (&'static str, u32, Option<EngineTime>) {
    match state {
        DeliveryState::Pending { next_attempt } => {
            ("pending", next_attempt.saturating_sub(1), None)
        }
        DeliveryState::Dispatching { attempt, .. } => ("dispatching", *attempt, None),
        DeliveryState::Retryable {
            attempt,
            next_retry_at,
        } => ("retryable", *attempt, Some(*next_retry_at)),
        DeliveryState::Accepted { .. } => ("accepted", 0, None),
        DeliveryState::Failed { .. } => ("failed", 0, None),
        DeliveryState::Retired { attempt, .. } => ("retired", *attempt, None),
        DeliveryState::Uncertain { attempt, .. } => ("uncertain", *attempt, None),
        DeliveryState::Discarded { .. } => ("discarded", 0, None),
    }
}

/// The columns a delivery writes.
pub(crate) struct DeliveryColumns {
    pub(crate) delivery_id: String,
    pub(crate) wake_id: String,
    pub(crate) occurrence_id: String,
    pub(crate) mail_message_id: String,
    pub(crate) covered_through_at: String,
    pub(crate) state: String,
    pub(crate) attempt_count: i64,
    pub(crate) next_retry_at: Option<String>,
    pub(crate) state_json: String,
    pub(crate) handoff_json: String,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

impl DeliveryRecord {
    pub(crate) fn columns(&self) -> Result<DeliveryColumns, StoreFailure> {
        let delivery = &self.delivery;
        let (state, attempts, next_retry_at) = delivery_summary(&delivery.state);
        Ok(DeliveryColumns {
            delivery_id: delivery.delivery_id.as_str().to_owned(),
            wake_id: delivery.handoff.origin.wake_id.as_str().to_owned(),
            occurrence_id: delivery.handoff.origin.occurrence_id.as_str().to_owned(),
            mail_message_id: delivery.handoff.message_id.as_str().to_owned(),
            covered_through_at: format_utc_millis(self.covered_through_at),
            state: state.to_owned(),
            attempt_count: i64::from(attempts),
            next_retry_at: next_retry_at.map(format_utc_millis),
            state_json: encode_json(
                &StoredDeliveryState::of(&delivery.state),
                "automation_wake_deliveries.state_json",
            )?,
            handoff_json: encode_json(
                &delivery.handoff,
                "automation_wake_deliveries.handoff_json",
            )?,
            created_at: format_utc_millis(self.created_at),
            updated_at: format_utc_millis(self.updated_at),
        })
    }
}

impl StoredWakeDelivery {
    /// Decodes the row of a delivery of a wake made by `creator`.
    pub(crate) fn decode(self, creator: &WakeCreator) -> Result<DeliveryRecord, StoreFailure> {
        let column = |name: &str| format!("automation_wake_deliveries.{name}");
        let state = decode_json::<StoredDeliveryState>(
            &self.state_json,
            "automation_wake_deliveries.state_json",
        )?
        .into_state();
        let (tag, attempts, next_retry_at) = delivery_summary(&state);
        if tag != self.state {
            return Err(corrupt(&column("state")));
        }
        if i64::from(attempts) != self.attempt_count {
            return Err(corrupt(&column("attempt_count")));
        }
        if next_retry_at.map(format_utc_millis) != self.next_retry_at {
            return Err(corrupt(&column("next_retry_at")));
        }
        let handoff = decode_json::<HandoffRequest>(
            &self.handoff_json,
            "automation_wake_deliveries.handoff_json",
        )?;
        if handoff.origin.wake_id.as_str() != self.wake_id
            || handoff.origin.occurrence_id.as_str() != self.occurrence_id
            || handoff.message_id.as_str() != self.mail_message_id
        {
            return Err(corrupt(&column("handoff_json")));
        }
        let created_at = time(&self.created_at, "automation_wake_deliveries.created_at")?;
        let updated_at = time(&self.updated_at, "automation_wake_deliveries.updated_at")?;
        if updated_at < created_at {
            return Err(corrupt(&column("updated_at")));
        }
        Ok(DeliveryRecord {
            delivery: WakeDelivery {
                delivery_id: self
                    .delivery_id
                    .try_into()
                    .map_err(|_| corrupt("automation_wake_deliveries.delivery_id"))?,
                creator: creator.clone(),
                handoff,
                state,
            },
            covered_through_at: time(
                &self.covered_through_at,
                "automation_wake_deliveries.covered_through_at",
            )?,
            created_at,
            updated_at,
        })
    }
}
