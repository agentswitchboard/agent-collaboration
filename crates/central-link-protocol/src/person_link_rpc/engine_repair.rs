//! Organization engine inspection and repair by an admitted person.
use fleet_identity_protocol::{OrganizationId, UnixMillis};
use fleet_rpc::{IndependentReplyRpc, Rpc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use uuid::Uuid;
use workspace_ids::RequestId;

pub struct EngineRepairRpc;

impl IndependentReplyRpc for EngineRepairRpc {}
impl Rpc for EngineRepairRpc {
    type Target = OrganizationId;
    type Request = OrganizationEngineRepairRequest;
    type Reply = OrganizationEngineRepairReply;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "u16", into = "u16")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct PersonEngineRetiredPageLimit(#[schemars(range(min = 1, max = 100))] u16);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("retired attempt page limit is outside 1..=100")]
pub struct InvalidPersonEngineRetiredPageLimit;

impl TryFrom<u16> for PersonEngineRetiredPageLimit {
    type Error = InvalidPersonEngineRetiredPageLimit;
    fn try_from(limit: u16) -> Result<Self, Self::Error> {
        (1..=100)
            .contains(&limit)
            .then_some(Self(limit))
            .ok_or(InvalidPersonEngineRetiredPageLimit)
    }
}
impl From<PersonEngineRetiredPageLimit> for u16 {
    fn from(limit: PersonEngineRetiredPageLimit) -> Self {
        limit.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum EngineRepairKind {
    S4aWake,
    S4aWakeDelivery,
    WakeTimer,
    AutomationTimer,
    DirectMessage,
    SystemMessageExpiry,
    NoticeWindow,
    S4bSchedule,
    S4bScheduleRun,
    WorkspaceDrain,
    EngineSource,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum EngineRepairFailureClass {
    CorruptRow,
    ConstraintViolated,
    StatementRejected,
    Refused,
    OtherStoreUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "operation",
    rename_all_fields = "camelCase",
    rename_all = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OrganizationEngineRepairRequest {
    Health {},
    ListRetired {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[schemars(with = "Option<String>", extend("format" = "uuid"))]
        #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = Option<String>))]
        after: Option<Uuid>,
        limit: PersonEngineRetiredPageLimit,
    },
    Retry {
        operation_id: RequestId,
        #[schemars(with = "String", extend("format" = "uuid"))]
        #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = String))]
        attempt_id: Uuid,
    },
    Discard {
        operation_id: RequestId,
        #[schemars(with = "String", extend("format" = "uuid"))]
        #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = String))]
        attempt_id: Uuid,
    },
}

impl OrganizationEngineRepairRequest {
    #[must_use]
    pub const fn is_read(&self) -> bool {
        match self {
            Self::Health {} | Self::ListRetired { .. } => true,
            Self::Retry { .. } | Self::Discard { .. } => false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "result",
    rename_all_fields = "camelCase",
    rename_all = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OrganizationEngineRepairReply {
    Health {
        kinds: Vec<EngineRepairKindHealth>,
        alarm_at_millis: Option<UnixMillis>,
        alarm_missing: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        has_retired_wake_deliveries: bool,
    },
    Retired {
        items: Vec<EngineRepairRetiredItem>,
        #[schemars(with = "Option<String>", extend("format" = "uuid"))]
        #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = Option<String>))]
        next: Option<Uuid>,
    },
    Retried {},
    Discarded {},
    Refused {
        reason: OrganizationEngineRepairRefusal,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct EngineRepairKindHealth {
    pub kind: EngineRepairKind,
    pub failing: u32,
    pub retired: u32,
    pub oldest_first_failed_at_millis: Option<UnixMillis>,
    pub last_failure: Option<EngineRepairFailureClass>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct EngineRepairRetiredItem {
    #[schemars(with = "String", extend("format" = "uuid"))]
    #[cfg_attr(all(feature = "wire-export", not(target_arch = "wasm32")), specta(type = String))]
    pub attempt_id: Uuid,
    pub kind: EngineRepairKind,
    pub subject_key: String,
    pub failure_class: EngineRepairFailureClass,
    pub count: u32,
    pub retired_at_millis: UnixMillis,
    pub last_failure: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all_fields = "camelCase",
    rename_all = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OrganizationEngineRepairRefusal {
    NotPermitted {},
    SecondFactorRequired { within_seconds: NonZeroU32 },
    Conflict {},
    NotFound {},
    NotRetired {},
    DiscardUnsupported {},
    Stale {},
    SubjectUnreadable {},
}

#[cfg(test)]
#[path = "engine_repair_test.rs"]
mod tests;
