#![deny(clippy::wildcard_enum_match_arm)]
//! The stored form of an S4a wake and its strict decoder. A row is corrupt, never coerced,
//! when any value is unknown, out of range, in a non-canonical text, or contradicts another
//! column of the same row.
use crate::s4a_store_values::{decode_json, encode_json, from_token, required, time, token};
use crate::s4a_wake_model::{
    AdmittedWake, SavedWakeMessage, TrackedWake, WakeCreator, WakeDeliveryLink, WakeFirstFire,
};
use crate::s4a_wake_rules::admitted_timing_holds;
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use workspace_ids::{CentralSessionId, ChangeId, SessionRef};
use workspace_model::automation_timing::{FinishReason, TimingRule, WakeState};
use workspace_model::central_mail::MessageDelivery;

/// The `wake_kind` of every S4a wake row.
pub(crate) const S4A_WAKE_KIND: &str = "s4a";

/// One S4a wake row as SQLite returns it.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct StoredS4aWake {
    pub(crate) wake_id: Option<String>,
    pub(crate) target: String,
    pub(crate) due_at: String,
    pub(crate) text: String,
    pub(crate) state: String,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
    pub(crate) wake_kind: String,
    pub(crate) created_by: Option<String>,
    pub(crate) delivery_mode: Option<String>,
    pub(crate) generation_guard: Option<String>,
    pub(crate) timing_rule: Option<String>,
    pub(crate) expires_at: Option<String>,
    pub(crate) next_due_at: Option<String>,
    pub(crate) first_fire_json: Option<String>,
    pub(crate) delivery_link_json: Option<String>,
    pub(crate) finished_reason: Option<String>,
    pub(crate) latest_change_id: Option<String>,
    pub(crate) target_machine_id: Option<String>,
    pub(crate) target_session_id: Option<String>,
    pub(crate) created_by_key: Option<String>,
    pub(crate) target_central_session_id: Option<String>,
}

/// A creator in the one spelling the slot and visibility columns compare. A machine id never
/// holds a colon, so the session form cannot be mistaken for another session's.
pub(crate) fn creator_key(creator: &WakeCreator) -> String {
    match creator {
        WakeCreator::Session { session } => format!(
            "session:{}:{}",
            session.machine_id.as_str(),
            session.session_id.as_str()
        ),
        WakeCreator::Owner { person_id } => format!("owner:{}", person_id.as_str()),
    }
}

/// A wake as the service holds it: the tracked wake, the change that last moved it, and
/// when the row was written.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WakeRecord {
    pub(crate) wake: TrackedWake,
    pub(crate) target_central_session_id: Option<CentralSessionId>,
    pub(crate) latest_change_id: ChangeId,
    pub(crate) updated_at: EngineTime,
}

/// The columns an S4a wake writes.
pub(crate) struct WakeColumns {
    pub(crate) wake_id: String,
    pub(crate) target: String,
    pub(crate) due_at: String,
    pub(crate) text: String,
    pub(crate) state: String,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
    pub(crate) created_by: String,
    pub(crate) delivery_mode: String,
    pub(crate) generation_guard: Option<String>,
    pub(crate) timing_rule: String,
    pub(crate) expires_at: String,
    pub(crate) next_due_at: Option<String>,
    pub(crate) first_fire_json: Option<String>,
    pub(crate) delivery_link_json: Option<String>,
    pub(crate) finished_reason: Option<String>,
    pub(crate) latest_change_id: String,
    pub(crate) target_machine_id: String,
    pub(crate) target_session_id: String,
    pub(crate) created_by_key: String,
    pub(crate) target_central_session_id: Option<String>,
}

impl WakeRecord {
    pub(crate) fn columns(&self) -> Result<WakeColumns, StoreFailure> {
        let definition = &self.wake.definition;
        let (state, finished_reason) = state_columns(self.wake.state);
        Ok(WakeColumns {
            wake_id: definition.wake_id.as_str().to_owned(),
            target: encode_json(&definition.message.target, "automation_wakes.target")?,
            due_at: format_utc_millis(definition.first_due_at),
            text: definition.message.text.as_str().to_owned(),
            state: state.to_owned(),
            created_at: format_utc_millis(definition.created_at),
            updated_at: format_utc_millis(self.updated_at),
            created_by: encode_json(&definition.creator, "automation_wakes.created_by")?,
            delivery_mode: token(
                &definition.message.delivery,
                "automation_wakes.delivery_mode",
            )?,
            generation_guard: definition
                .message
                .generation_guard
                .as_ref()
                .map(|guard| token(guard, "automation_wakes.generation_guard"))
                .transpose()?,
            timing_rule: encode_json(&definition.timing, "automation_wakes.timing_rule")?,
            expires_at: format_utc_millis(definition.expires_at),
            next_due_at: self.wake.next_due_at.map(format_utc_millis),
            first_fire_json: self
                .wake
                .first_fire
                .as_ref()
                .map(|fire| encode_json(fire, "automation_wakes.first_fire_json"))
                .transpose()?,
            delivery_link_json: self
                .wake
                .delivery
                .as_ref()
                .map(|link| encode_json(link, "automation_wakes.delivery_link_json"))
                .transpose()?,
            finished_reason: finished_reason.map(str::to_owned),
            latest_change_id: self.latest_change_id.as_str().to_owned(),
            target_machine_id: definition.message.target.machine_id.as_str().to_owned(),
            target_session_id: definition.message.target.session_id.as_str().to_owned(),
            created_by_key: creator_key(&definition.creator),
            target_central_session_id: self
                .target_central_session_id
                .as_ref()
                .map(|id| id.as_str().to_owned()),
        })
    }
}

fn state_columns(state: WakeState) -> (&'static str, Option<&'static str>) {
    match state {
        WakeState::Active => ("active", None),
        WakeState::Paused => ("paused", None),
        WakeState::Cancelled => ("cancelled", None),
        WakeState::Finished {
            reason: FinishReason::Completed,
        } => ("finished", Some("completed")),
        WakeState::Finished {
            reason: FinishReason::TimeLimit,
        } => ("finished", Some("timeLimit")),
    }
}

/// The stored `state` an S4a wake in `state` is written with.
pub(crate) fn state_tag(state: WakeState) -> &'static str {
    state_columns(state).0
}

impl StoredS4aWake {
    pub(crate) fn decode(self) -> Result<WakeRecord, StoreFailure> {
        if self.wake_kind != S4A_WAKE_KIND {
            return Err(corrupt("automation_wakes.wake_kind"));
        }
        let state = match (self.state.as_str(), self.finished_reason.as_deref()) {
            ("active", None) => WakeState::Active,
            ("paused", None) => WakeState::Paused,
            ("cancelled", None) => WakeState::Cancelled,
            ("finished", Some("completed")) => WakeState::Finished {
                reason: FinishReason::Completed,
            },
            ("finished", Some("timeLimit")) => WakeState::Finished {
                reason: FinishReason::TimeLimit,
            },
            _ => return Err(corrupt("automation_wakes.state")),
        };
        let created_at = time(&self.created_at, "automation_wakes.created_at")?;
        let updated_at = time(&self.updated_at, "automation_wakes.updated_at")?;
        let first_due_at = time(&self.due_at, "automation_wakes.due_at")?;
        let expires_at = time(
            required(self.expires_at.as_deref(), "automation_wakes.expires_at")?,
            "automation_wakes.expires_at",
        )?;
        if updated_at < created_at {
            return Err(corrupt("automation_wakes.updated_at"));
        }
        if first_due_at < created_at || first_due_at >= expires_at {
            return Err(corrupt("automation_wakes.due_at"));
        }
        let next_due_at = self
            .next_due_at
            .as_deref()
            .map(|next| time(next, "automation_wakes.next_due_at"))
            .transpose()?;
        let next_due_fits = match (state, next_due_at) {
            (WakeState::Active, Some(next)) => next >= first_due_at && next < expires_at,
            (WakeState::Paused, Some(next)) => next >= first_due_at,
            (WakeState::Paused, None) => true,
            (WakeState::Cancelled | WakeState::Finished { .. }, None) => true,
            (WakeState::Active, None)
            | (WakeState::Cancelled | WakeState::Finished { .. }, Some(_)) => false,
        };
        if !next_due_fits {
            return Err(corrupt("automation_wakes.next_due_at"));
        }
        let definition = AdmittedWake {
            wake_id: required(self.wake_id.as_deref(), "automation_wakes.wake_id")?
                .parse()
                .map_err(|_| corrupt("automation_wakes.wake_id"))?,
            creator: decode_json::<WakeCreator>(
                required(self.created_by.as_deref(), "automation_wakes.created_by")?,
                "automation_wakes.created_by",
            )?,
            message: SavedWakeMessage {
                target: decode_json::<SessionRef>(&self.target, "automation_wakes.target")?,
                text: self
                    .text
                    .try_into()
                    .map_err(|_| corrupt("automation_wakes.text"))?,
                delivery: from_token::<MessageDelivery>(
                    required(
                        self.delivery_mode.as_deref(),
                        "automation_wakes.delivery_mode",
                    )?,
                    "automation_wakes.delivery_mode",
                )?,
                generation_guard: self
                    .generation_guard
                    .as_deref()
                    .map(|guard| from_token(guard, "automation_wakes.generation_guard"))
                    .transpose()?,
            },
            timing: decode_json::<TimingRule>(
                required(self.timing_rule.as_deref(), "automation_wakes.timing_rule")?,
                "automation_wakes.timing_rule",
            )?,
            created_at,
            first_due_at,
            expires_at,
        };
        // R2/R3: only timing admission could have written; occurrence arithmetic never runs
        // on a damaged rule (a zero interval, an off-grid step, an end past its bound).
        if !admitted_timing_holds(&definition.timing, created_at, first_due_at, expires_at) {
            return Err(corrupt("automation_wakes.timing_rule"));
        }
        let target = &definition.message.target;
        if self.target_machine_id.as_deref() != Some(target.machine_id.as_str())
            || self.target_session_id.as_deref() != Some(target.session_id.as_str())
            || encode_json(target, "automation_wakes.target")? != self.target
        {
            return Err(corrupt("automation_wakes.target"));
        }
        if self.created_by_key.as_deref() != Some(creator_key(&definition.creator).as_str())
            || self.created_by.as_deref()
                != Some(encode_json(&definition.creator, "automation_wakes.created_by")?.as_str())
        {
            return Err(corrupt("automation_wakes.created_by"));
        }
        let first_fire = self
            .first_fire_json
            .as_deref()
            .map(|fire| decode_json::<WakeFirstFire>(fire, "automation_wakes.first_fire_json"))
            .transpose()?;
        let delivery = self
            .delivery_link_json
            .as_deref()
            .map(|link| {
                decode_json::<WakeDeliveryLink>(link, "automation_wakes.delivery_link_json")
            })
            .transpose()?;
        if first_fire.is_none() != delivery.is_none() {
            return Err(corrupt("automation_wakes.first_fire_json"));
        }
        let latest_change_id = required(
            self.latest_change_id.as_deref(),
            "automation_wakes.latest_change_id",
        )?
        .parse()
        .map_err(|_| corrupt("automation_wakes.latest_change_id"))?;
        let target_central_session_id = self
            .target_central_session_id
            .as_deref()
            .map(|value| {
                value
                    .parse::<CentralSessionId>()
                    .map_err(|_| corrupt("automation_wakes.target_central_session_id"))
            })
            .transpose()?;
        Ok(WakeRecord {
            wake: TrackedWake {
                definition,
                state,
                next_due_at,
                first_fire,
                delivery,
            },
            target_central_session_id,
            latest_change_id,
            updated_at,
        })
    }
}

#[cfg(test)]
#[path = "s4a_wake_store_rows_test.rs"]
mod tests;
