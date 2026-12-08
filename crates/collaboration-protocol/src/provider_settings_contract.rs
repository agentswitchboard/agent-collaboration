//! Immediate, actor-bound provider Session setting changes.

use crate::{EffectiveProviderSettings, ProviderIdentity, ProviderSettingName, SessionRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSettingsSetRequest {
    pub target: SessionRef,
    pub actor: ProviderIdentity,
    pub setting: ProviderSettingName,
    pub value: String,
    /// The Mac owner's approved `session_full_access` for moving this running
    /// session into this full-access mode once (D119, P1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_access_approval_id: Option<workspace_ids::SessionApprovalId>,
}

#[derive(Clone, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSettingsAcceptRequest {
    pub target: SessionRef,
    pub actor: ProviderIdentity,
}

#[derive(Clone, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSettingsResult {
    pub target: SessionRef,
    pub effective_settings: EffectiveProviderSettings,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderSettingsFailureKind {
    WrongActor,
    NotFound,
    Busy,
    InvalidSetting,
    ProviderRejected,
    OutcomeUnknown,
    Unavailable,
    Overloaded,
}

#[derive(Clone, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSettingsFailure {
    pub kind: ProviderSettingsFailureKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<crate::ConversationOperationFailureStage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<SessionRef>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting: Option<ProviderSettingName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub advertised: Vec<String>,
}
