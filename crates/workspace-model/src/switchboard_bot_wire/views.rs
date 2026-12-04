#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Validated wire views for Switchboard bots, internal bot sessions, and bot approval provenance.
use super::values::{
    ApprovalOriginKind, BotApprovalState, BotInternalSessionState, SwitchboardBotHarnessKind,
    SwitchboardBotState, deserialize_map_only,
};
use crate::{PostText, ResourceName, Timestamp};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use workspace_ids::{
    ApprovalRequestId, BotSessionId, MachineId, PersonId, SwitchboardBotId, WorkspaceId,
};

/// Why a decoded or constructed [`SwitchboardBotView`] breaks cross-field invariants.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SwitchboardBotViewError {
    #[error("revocation metadata fields must be either all present or all absent")]
    IncompleteRevocationMetadata,
    #[error("an active Switchboard bot cannot carry revocation metadata")]
    ActiveCannotHaveRevocation,
    #[error("a revoked Switchboard bot must carry complete revocation metadata")]
    RevokedRequiresRevocation,
}

/// Raw fields of [`SwitchboardBotView`] prior to cross-field state/metadata validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SwitchboardBotViewParts {
    pub bot_id: SwitchboardBotId,
    pub workspace_id: WorkspaceId,
    pub display_name: ResourceName,
    pub harness_kind: SwitchboardBotHarnessKind,
    pub state: SwitchboardBotState,
    pub registered_by_person_id: PersonId,
    pub revoked_by_person_id: Option<PersonId>,
    pub revoked_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl<'de> Deserialize<'de> for SwitchboardBotViewParts {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            bot_id: SwitchboardBotId,
            workspace_id: WorkspaceId,
            display_name: ResourceName,
            harness_kind: SwitchboardBotHarnessKind,
            state: SwitchboardBotState,
            registered_by_person_id: PersonId,
            revoked_by_person_id: Option<PersonId>,
            revoked_at: Option<Timestamp>,
            created_at: Timestamp,
            updated_at: Timestamp,
        }

        let raw: Raw = deserialize_map_only(input, "a switchboard bot view object")?;
        Ok(Self {
            bot_id: raw.bot_id,
            workspace_id: raw.workspace_id,
            display_name: raw.display_name,
            harness_kind: raw.harness_kind,
            state: raw.state,
            registered_by_person_id: raw.registered_by_person_id,
            revoked_by_person_id: raw.revoked_by_person_id,
            revoked_at: raw.revoked_at,
            created_at: raw.created_at,
            updated_at: raw.updated_at,
        })
    }
}

/// Wire view of one registered Switchboard bot with validated cross-field invariants.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SwitchboardBotView {
    bot_id: SwitchboardBotId,
    workspace_id: WorkspaceId,
    display_name: ResourceName,
    harness_kind: SwitchboardBotHarnessKind,
    state: SwitchboardBotState,
    registered_by_person_id: PersonId,
    revoked_by_person_id: Option<PersonId>,
    revoked_at: Option<Timestamp>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl JsonSchema for SwitchboardBotView {
    fn schema_name() -> Cow<'static, str> {
        "SwitchboardBotView".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let branch =
            |generator: &mut SchemaGenerator, state_const: &str, revoked: bool| -> Schema {
                let bot_id = generator.subschema_for::<SwitchboardBotId>();
                let workspace_id = generator.subschema_for::<WorkspaceId>();
                let display_name = generator.subschema_for::<ResourceName>();
                let harness_kind = generator.subschema_for::<SwitchboardBotHarnessKind>();
                let registered_by = generator.subschema_for::<PersonId>();
                let (revoked_by, revoked_at) = if revoked {
                    (
                        generator.subschema_for::<PersonId>(),
                        generator.subschema_for::<Timestamp>(),
                    )
                } else {
                    (
                        json_schema!({ "type": "null" }),
                        json_schema!({ "type": "null" }),
                    )
                };
                let created_at = generator.subschema_for::<Timestamp>();
                let updated_at = generator.subschema_for::<Timestamp>();
                let mut required = vec![
                    "botId",
                    "workspaceId",
                    "displayName",
                    "harnessKind",
                    "state",
                    "registeredByPersonId",
                    "createdAt",
                    "updatedAt",
                ];
                if revoked {
                    required.extend(["revokedByPersonId", "revokedAt"]);
                }
                json_schema!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": required,
                    "properties": {
                        "botId": bot_id,
                        "workspaceId": workspace_id,
                        "displayName": display_name,
                        "harnessKind": harness_kind,
                        "state": { "type": "string", "const": state_const },
                        "registeredByPersonId": registered_by,
                        "revokedByPersonId": revoked_by,
                        "revokedAt": revoked_at,
                        "createdAt": created_at,
                        "updatedAt": updated_at
                    }
                })
            };
        let active = branch(generator, "active", false);
        let revoked = branch(generator, "revoked", true);
        json_schema!({ "oneOf": [active, revoked] })
    }
}

impl SwitchboardBotView {
    /// Construct a guaranteed-valid `Active` Switchboard bot view with absent revocation metadata.
    #[must_use]
    pub fn new_active(
        bot_id: SwitchboardBotId,
        workspace_id: WorkspaceId,
        display_name: ResourceName,
        harness_kind: SwitchboardBotHarnessKind,
        registered_by_person_id: PersonId,
        at: Timestamp,
    ) -> Self {
        Self {
            bot_id,
            workspace_id,
            display_name,
            harness_kind,
            state: SwitchboardBotState::Active,
            registered_by_person_id,
            revoked_by_person_id: None,
            revoked_at: None,
            created_at: at,
            updated_at: at,
        }
    }

    /// Construct a guaranteed-valid `Revoked` Switchboard bot view with complete revocation metadata.
    #[must_use]
    pub fn into_revoked(&self, revoked_by_person_id: PersonId, revoked_at: Timestamp) -> Self {
        Self {
            bot_id: self.bot_id.clone(),
            workspace_id: self.workspace_id.clone(),
            display_name: self.display_name.clone(),
            harness_kind: self.harness_kind,
            state: SwitchboardBotState::Revoked,
            registered_by_person_id: self.registered_by_person_id.clone(),
            revoked_by_person_id: Some(revoked_by_person_id),
            revoked_at: Some(revoked_at),
            created_at: self.created_at,
            updated_at: revoked_at,
        }
    }

    #[must_use]
    pub fn bot_id(&self) -> &SwitchboardBotId {
        &self.bot_id
    }

    #[must_use]
    pub fn workspace_id(&self) -> &WorkspaceId {
        &self.workspace_id
    }

    #[must_use]
    pub fn display_name(&self) -> &ResourceName {
        &self.display_name
    }

    #[must_use]
    pub fn harness_kind(&self) -> SwitchboardBotHarnessKind {
        self.harness_kind
    }

    #[must_use]
    pub fn state(&self) -> SwitchboardBotState {
        self.state
    }

    #[must_use]
    pub fn registered_by_person_id(&self) -> &PersonId {
        &self.registered_by_person_id
    }

    #[must_use]
    pub fn revoked_by_person_id(&self) -> Option<&PersonId> {
        self.revoked_by_person_id.as_ref()
    }

    #[must_use]
    pub fn revoked_at(&self) -> Option<Timestamp> {
        self.revoked_at
    }

    #[must_use]
    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    #[must_use]
    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }
}

impl TryFrom<SwitchboardBotViewParts> for SwitchboardBotView {
    type Error = SwitchboardBotViewError;

    fn try_from(parts: SwitchboardBotViewParts) -> Result<Self, Self::Error> {
        let has_revocation = match (&parts.revoked_by_person_id, parts.revoked_at) {
            (Some(_), Some(_)) => true,
            (None, None) => false,
            (Some(_), None) | (None, Some(_)) => {
                return Err(SwitchboardBotViewError::IncompleteRevocationMetadata);
            }
        };
        match (parts.state, has_revocation) {
            (SwitchboardBotState::Active, false) | (SwitchboardBotState::Revoked, true) => {}
            (SwitchboardBotState::Active, true) => {
                return Err(SwitchboardBotViewError::ActiveCannotHaveRevocation);
            }
            (SwitchboardBotState::Revoked, false) => {
                return Err(SwitchboardBotViewError::RevokedRequiresRevocation);
            }
        }
        Ok(Self {
            bot_id: parts.bot_id,
            workspace_id: parts.workspace_id,
            display_name: parts.display_name,
            harness_kind: parts.harness_kind,
            state: parts.state,
            registered_by_person_id: parts.registered_by_person_id,
            revoked_by_person_id: parts.revoked_by_person_id,
            revoked_at: parts.revoked_at,
            created_at: parts.created_at,
            updated_at: parts.updated_at,
        })
    }
}

impl<'de> Deserialize<'de> for SwitchboardBotView {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let parts = SwitchboardBotViewParts::deserialize(input)?;
        Self::try_from(parts).map_err(serde::de::Error::custom)
    }
}

/// Why a decoded or constructed [`BotInternalSessionView`] breaks cross-field invariants.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum BotInternalSessionViewError {
    #[error("an active internal bot session cannot carry endedAt")]
    ActiveCannotHaveEndedAt,
    #[error("an ended internal bot session must carry endedAt")]
    EndedRequiresEndedAt,
}

/// Raw fields of [`BotInternalSessionView`] prior to cross-field validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BotInternalSessionViewParts {
    pub bot_session_id: BotSessionId,
    pub bot_id: SwitchboardBotId,
    pub workspace_id: WorkspaceId,
    pub state: BotInternalSessionState,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl<'de> Deserialize<'de> for BotInternalSessionViewParts {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            bot_session_id: BotSessionId,
            bot_id: SwitchboardBotId,
            workspace_id: WorkspaceId,
            state: BotInternalSessionState,
            started_at: Timestamp,
            ended_at: Option<Timestamp>,
            created_at: Timestamp,
            updated_at: Timestamp,
        }

        let raw: Raw = deserialize_map_only(input, "a bot internal session view object")?;
        Ok(Self {
            bot_session_id: raw.bot_session_id,
            bot_id: raw.bot_id,
            workspace_id: raw.workspace_id,
            state: raw.state,
            started_at: raw.started_at,
            ended_at: raw.ended_at,
            created_at: raw.created_at,
            updated_at: raw.updated_at,
        })
    }
}

/// Wire view of one internal session owned by a Switchboard bot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotInternalSessionView {
    bot_session_id: BotSessionId,
    bot_id: SwitchboardBotId,
    workspace_id: WorkspaceId,
    state: BotInternalSessionState,
    started_at: Timestamp,
    ended_at: Option<Timestamp>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl JsonSchema for BotInternalSessionView {
    fn schema_name() -> Cow<'static, str> {
        "BotInternalSessionView".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let branch = |generator: &mut SchemaGenerator, state_const: &str, ended: bool| -> Schema {
            let bot_session_id = generator.subschema_for::<BotSessionId>();
            let bot_id = generator.subschema_for::<SwitchboardBotId>();
            let workspace_id = generator.subschema_for::<WorkspaceId>();
            let started_at = generator.subschema_for::<Timestamp>();
            let ended_at = if ended {
                generator.subschema_for::<Timestamp>()
            } else {
                json_schema!({ "type": "null" })
            };
            let created_at = generator.subschema_for::<Timestamp>();
            let updated_at = generator.subschema_for::<Timestamp>();
            let mut required = vec![
                "botSessionId",
                "botId",
                "workspaceId",
                "state",
                "startedAt",
                "createdAt",
                "updatedAt",
            ];
            if ended {
                required.push("endedAt");
            }
            json_schema!({
                "type": "object",
                "additionalProperties": false,
                "required": required,
                "properties": {
                    "botSessionId": bot_session_id,
                    "botId": bot_id,
                    "workspaceId": workspace_id,
                    "state": { "type": "string", "const": state_const },
                    "startedAt": started_at,
                    "endedAt": ended_at,
                    "createdAt": created_at,
                    "updatedAt": updated_at
                }
            })
        };
        let active = branch(generator, "active", false);
        let ended = branch(generator, "ended", true);
        json_schema!({ "oneOf": [active, ended] })
    }
}

impl BotInternalSessionView {
    /// Construct a guaranteed-valid `Active` internal bot session with absent `ended_at`.
    #[must_use]
    pub fn new_active(
        bot_session_id: BotSessionId,
        bot_id: SwitchboardBotId,
        workspace_id: WorkspaceId,
        at: Timestamp,
    ) -> Self {
        Self {
            bot_session_id,
            bot_id,
            workspace_id,
            state: BotInternalSessionState::Active,
            started_at: at,
            ended_at: None,
            created_at: at,
            updated_at: at,
        }
    }

    /// Construct a guaranteed-valid `Ended` internal bot session with present `ended_at`.
    #[must_use]
    pub fn into_ended(&self, ended_at: Timestamp) -> Self {
        Self {
            bot_session_id: self.bot_session_id.clone(),
            bot_id: self.bot_id.clone(),
            workspace_id: self.workspace_id.clone(),
            state: BotInternalSessionState::Ended,
            started_at: self.started_at,
            ended_at: Some(ended_at),
            created_at: self.created_at,
            updated_at: ended_at,
        }
    }

    #[must_use]
    pub fn bot_session_id(&self) -> &BotSessionId {
        &self.bot_session_id
    }

    #[must_use]
    pub fn bot_id(&self) -> &SwitchboardBotId {
        &self.bot_id
    }

    #[must_use]
    pub fn workspace_id(&self) -> &WorkspaceId {
        &self.workspace_id
    }

    #[must_use]
    pub fn state(&self) -> BotInternalSessionState {
        self.state
    }

    #[must_use]
    pub fn started_at(&self) -> Timestamp {
        self.started_at
    }

    #[must_use]
    pub fn ended_at(&self) -> Option<Timestamp> {
        self.ended_at
    }

    #[must_use]
    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    #[must_use]
    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }
}

impl TryFrom<BotInternalSessionViewParts> for BotInternalSessionView {
    type Error = BotInternalSessionViewError;

    fn try_from(parts: BotInternalSessionViewParts) -> Result<Self, Self::Error> {
        match (parts.state, parts.ended_at.is_some()) {
            (BotInternalSessionState::Active, false) | (BotInternalSessionState::Ended, true) => {}
            (BotInternalSessionState::Active, true) => {
                return Err(BotInternalSessionViewError::ActiveCannotHaveEndedAt);
            }
            (BotInternalSessionState::Ended, false) => {
                return Err(BotInternalSessionViewError::EndedRequiresEndedAt);
            }
        }
        Ok(Self {
            bot_session_id: parts.bot_session_id,
            bot_id: parts.bot_id,
            workspace_id: parts.workspace_id,
            state: parts.state,
            started_at: parts.started_at,
            ended_at: parts.ended_at,
            created_at: parts.created_at,
            updated_at: parts.updated_at,
        })
    }
}

impl<'de> Deserialize<'de> for BotInternalSessionView {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let parts = BotInternalSessionViewParts::deserialize(input)?;
        Self::try_from(parts).map_err(serde::de::Error::custom)
    }
}

/// Why a decoded or constructed [`BotApprovalProvenanceView`] breaks Switchboard-bot provenance invariants.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum BotApprovalProvenanceViewError {
    #[error("Switchboard bot approval provenance requires originKind = switchboard_bot")]
    OriginKindMustBeSwitchboardBot,
    #[error("Switchboard bot approval provenance requires machineId = null")]
    MachineIdMustBeNull,
}

/// Raw fields of [`BotApprovalProvenanceView`] prior to provenance validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BotApprovalProvenanceViewParts {
    pub approval_request_id: ApprovalRequestId,
    pub bot_id: SwitchboardBotId,
    pub bot_session_id: Option<BotSessionId>,
    pub origin_kind: ApprovalOriginKind,
    pub workspace_id: WorkspaceId,
    pub machine_id: Option<MachineId>,
    pub summary: PostText,
    pub state: BotApprovalState,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl<'de> Deserialize<'de> for BotApprovalProvenanceViewParts {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            approval_request_id: ApprovalRequestId,
            bot_id: SwitchboardBotId,
            bot_session_id: Option<BotSessionId>,
            origin_kind: ApprovalOriginKind,
            workspace_id: WorkspaceId,
            machine_id: Option<MachineId>,
            summary: PostText,
            state: BotApprovalState,
            created_at: Timestamp,
            updated_at: Timestamp,
        }

        let raw: Raw = deserialize_map_only(input, "a bot approval provenance view object")?;
        Ok(Self {
            approval_request_id: raw.approval_request_id,
            bot_id: raw.bot_id,
            bot_session_id: raw.bot_session_id,
            origin_kind: raw.origin_kind,
            workspace_id: raw.workspace_id,
            machine_id: raw.machine_id,
            summary: raw.summary,
            state: raw.state,
            created_at: raw.created_at,
            updated_at: raw.updated_at,
        })
    }
}

/// Wire view of one Switchboard-bot approval request with workspace-anchored provenance (`M2`).
/// Guarantees `origin_kind == ApprovalOriginKind::SwitchboardBot` and `machine_id == None`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotApprovalProvenanceView {
    approval_request_id: ApprovalRequestId,
    bot_id: SwitchboardBotId,
    bot_session_id: Option<BotSessionId>,
    origin_kind: ApprovalOriginKind,
    workspace_id: WorkspaceId,
    machine_id: Option<MachineId>,
    summary: PostText,
    state: BotApprovalState,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl JsonSchema for BotApprovalProvenanceView {
    fn schema_name() -> Cow<'static, str> {
        "BotApprovalProvenanceView".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let approval_request_id = generator.subschema_for::<ApprovalRequestId>();
        let bot_id = generator.subschema_for::<SwitchboardBotId>();
        let bot_session_id = generator.subschema_for::<Option<BotSessionId>>();
        let workspace_id = generator.subschema_for::<WorkspaceId>();
        let summary = generator.subschema_for::<PostText>();
        let state = generator.subschema_for::<BotApprovalState>();
        let created_at = generator.subschema_for::<Timestamp>();
        let updated_at = generator.subschema_for::<Timestamp>();
        json_schema!({
            "type": "object",
            "additionalProperties": false,
            "required": [
                "approvalRequestId",
                "botId",
                "originKind",
                "workspaceId",
                "summary",
                "state",
                "createdAt",
                "updatedAt"
            ],
            "properties": {
                "approvalRequestId": approval_request_id,
                "botId": bot_id,
                "botSessionId": bot_session_id,
                "originKind": { "type": "string", "const": "switchboard_bot" },
                "workspaceId": workspace_id,
                "machineId": { "type": "null" },
                "summary": summary,
                "state": state,
                "createdAt": created_at,
                "updatedAt": updated_at
            }
        })
    }
}

impl BotApprovalProvenanceView {
    /// Construct a guaranteed-valid Switchboard-bot approval provenance record (`origin_kind = SwitchboardBot`, `machine_id = None`).
    #[must_use]
    pub fn new_switchboard_bot(
        approval_request_id: ApprovalRequestId,
        bot_id: SwitchboardBotId,
        bot_session_id: Option<BotSessionId>,
        workspace_id: WorkspaceId,
        summary: PostText,
        state: BotApprovalState,
        at: Timestamp,
    ) -> Self {
        Self {
            approval_request_id,
            bot_id,
            bot_session_id,
            origin_kind: ApprovalOriginKind::SwitchboardBot,
            workspace_id,
            machine_id: None,
            summary,
            state,
            created_at: at,
            updated_at: at,
        }
    }

    #[must_use]
    pub fn approval_request_id(&self) -> &ApprovalRequestId {
        &self.approval_request_id
    }

    #[must_use]
    pub fn bot_id(&self) -> &SwitchboardBotId {
        &self.bot_id
    }

    #[must_use]
    pub fn bot_session_id(&self) -> Option<&BotSessionId> {
        self.bot_session_id.as_ref()
    }

    #[must_use]
    pub fn origin_kind(&self) -> ApprovalOriginKind {
        self.origin_kind
    }

    #[must_use]
    pub fn workspace_id(&self) -> &WorkspaceId {
        &self.workspace_id
    }

    #[must_use]
    pub fn machine_id(&self) -> Option<&MachineId> {
        self.machine_id.as_ref()
    }

    #[must_use]
    pub fn summary(&self) -> &PostText {
        &self.summary
    }

    #[must_use]
    pub fn state(&self) -> BotApprovalState {
        self.state
    }

    #[must_use]
    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }

    #[must_use]
    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }
}

impl TryFrom<BotApprovalProvenanceViewParts> for BotApprovalProvenanceView {
    type Error = BotApprovalProvenanceViewError;

    fn try_from(parts: BotApprovalProvenanceViewParts) -> Result<Self, Self::Error> {
        if parts.origin_kind != ApprovalOriginKind::SwitchboardBot {
            return Err(BotApprovalProvenanceViewError::OriginKindMustBeSwitchboardBot);
        }
        if parts.machine_id.is_some() {
            return Err(BotApprovalProvenanceViewError::MachineIdMustBeNull);
        }
        Ok(Self {
            approval_request_id: parts.approval_request_id,
            bot_id: parts.bot_id,
            bot_session_id: parts.bot_session_id,
            origin_kind: parts.origin_kind,
            workspace_id: parts.workspace_id,
            machine_id: None,
            summary: parts.summary,
            state: parts.state,
            created_at: parts.created_at,
            updated_at: parts.updated_at,
        })
    }
}

impl<'de> Deserialize<'de> for BotApprovalProvenanceView {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let parts = BotApprovalProvenanceViewParts::deserialize(input)?;
        Self::try_from(parts).map_err(serde::de::Error::custom)
    }
}
