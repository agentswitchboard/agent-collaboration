#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Validated wire views for bilateral workspace collaborations and shared-thread invitations.
//! The generated JSON Schema enforces object shape, field types, and phase-dependent metadata
//! presence/nullability; Rust construction and map-only Serde decode additionally enforce lexical
//! workspace-pair ordering and participant/peer workspace-ID relationships.
use super::values::{
    CanonicalWorkspacePair, CollaborationSide, WorkspaceCollaborationState, WorkspacePairError,
    deserialize_map_only,
};
use crate::Timestamp;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use workspace_ids::{PersonId, ThreadId, WorkspaceCollaborationId, WorkspaceId};

/// Why a decoded or constructed [`WorkspaceCollaborationView`] breaks cross-field invariants.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WorkspaceCollaborationViewError {
    #[error(transparent)]
    InvalidPair(#[from] WorkspacePairError),
    #[error("proposedByWorkspaceId must belong to the collaboration pair")]
    ProposerNotInPair,
    #[error("acceptance metadata fields must be either all present or all absent")]
    IncompleteAcceptanceMetadata,
    #[error("acceptedByWorkspaceId must belong to the collaboration pair")]
    AcceptorNotInPair,
    #[error("acceptedByWorkspaceId must be the peer workspace, never the proposing workspace")]
    ProposerCannotSelfApprove,
    #[error("revocation metadata fields must be either all present or all absent")]
    IncompleteRevocationMetadata,
    #[error("revokedByWorkspaceId must belong to the collaboration pair")]
    RevokerNotInPair,
    #[error("a proposed collaboration cannot carry acceptance metadata")]
    ProposedCannotHaveAcceptance,
    #[error("a proposed collaboration cannot carry revocation metadata")]
    ProposedCannotHaveRevocation,
    #[error("an active collaboration must carry complete acceptance metadata")]
    ActiveRequiresAcceptance,
    #[error("an active collaboration cannot carry revocation metadata")]
    ActiveCannotHaveRevocation,
    #[error("a revoked collaboration must carry complete revocation metadata")]
    RevokedRequiresRevocation,
}

/// Raw fields of [`WorkspaceCollaborationView`] prior to cross-field validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceCollaborationViewParts {
    pub collaboration_id: WorkspaceCollaborationId,
    pub workspace_a_id: WorkspaceId,
    pub workspace_b_id: WorkspaceId,
    pub state: WorkspaceCollaborationState,
    pub proposed_by_workspace_id: WorkspaceId,
    pub proposed_by_person_id: PersonId,
    pub accepted_by_workspace_id: Option<WorkspaceId>,
    pub accepted_by_person_id: Option<PersonId>,
    pub accepted_at: Option<Timestamp>,
    pub revoked_by_workspace_id: Option<WorkspaceId>,
    pub revoked_by_person_id: Option<PersonId>,
    pub revoked_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl<'de> Deserialize<'de> for WorkspaceCollaborationViewParts {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            collaboration_id: WorkspaceCollaborationId,
            workspace_a_id: WorkspaceId,
            workspace_b_id: WorkspaceId,
            state: WorkspaceCollaborationState,
            proposed_by_workspace_id: WorkspaceId,
            proposed_by_person_id: PersonId,
            accepted_by_workspace_id: Option<WorkspaceId>,
            accepted_by_person_id: Option<PersonId>,
            accepted_at: Option<Timestamp>,
            revoked_by_workspace_id: Option<WorkspaceId>,
            revoked_by_person_id: Option<PersonId>,
            revoked_at: Option<Timestamp>,
            created_at: Timestamp,
            updated_at: Timestamp,
        }

        let raw: Raw = deserialize_map_only(input, "a workspace collaboration view object")?;
        Ok(Self {
            collaboration_id: raw.collaboration_id,
            workspace_a_id: raw.workspace_a_id,
            workspace_b_id: raw.workspace_b_id,
            state: raw.state,
            proposed_by_workspace_id: raw.proposed_by_workspace_id,
            proposed_by_person_id: raw.proposed_by_person_id,
            accepted_by_workspace_id: raw.accepted_by_workspace_id,
            accepted_by_person_id: raw.accepted_by_person_id,
            accepted_at: raw.accepted_at,
            revoked_by_workspace_id: raw.revoked_by_workspace_id,
            revoked_by_person_id: raw.revoked_by_person_id,
            revoked_at: raw.revoked_at,
            created_at: raw.created_at,
            updated_at: raw.updated_at,
        })
    }
}

/// Wire view of one bilateral workspace collaboration with validated cross-field invariants.
/// Explicit `workspaceAId` / `workspaceBId` fields avoid `#[serde(flatten)]` with `deny_unknown_fields`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceCollaborationView {
    collaboration_id: WorkspaceCollaborationId,
    workspace_a_id: WorkspaceId,
    workspace_b_id: WorkspaceId,
    state: WorkspaceCollaborationState,
    proposed_by_workspace_id: WorkspaceId,
    proposed_by_person_id: PersonId,
    accepted_by_workspace_id: Option<WorkspaceId>,
    accepted_by_person_id: Option<PersonId>,
    accepted_at: Option<Timestamp>,
    revoked_by_workspace_id: Option<WorkspaceId>,
    revoked_by_person_id: Option<PersonId>,
    revoked_at: Option<Timestamp>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

impl JsonSchema for WorkspaceCollaborationView {
    fn schema_name() -> Cow<'static, str> {
        "WorkspaceCollaborationView".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let branch = |generator: &mut SchemaGenerator,
                      state_const: &str,
                      has_acceptance: bool,
                      has_revocation: bool|
         -> Schema {
            let collab_id = generator.subschema_for::<WorkspaceCollaborationId>();
            let ws_a = generator.subschema_for::<WorkspaceId>();
            let ws_b = generator.subschema_for::<WorkspaceId>();
            let proposed_ws = generator.subschema_for::<WorkspaceId>();
            let proposed_person = generator.subschema_for::<PersonId>();
            let null_schema = || json_schema!({ "type": "null" });
            let (acc_ws, acc_person, acc_at) = if has_acceptance {
                (
                    generator.subschema_for::<WorkspaceId>(),
                    generator.subschema_for::<PersonId>(),
                    generator.subschema_for::<Timestamp>(),
                )
            } else {
                (null_schema(), null_schema(), null_schema())
            };
            let (rev_ws, rev_person, rev_at) = if has_revocation {
                (
                    generator.subschema_for::<WorkspaceId>(),
                    generator.subschema_for::<PersonId>(),
                    generator.subschema_for::<Timestamp>(),
                )
            } else {
                (null_schema(), null_schema(), null_schema())
            };
            let created_at = generator.subschema_for::<Timestamp>();
            let updated_at = generator.subschema_for::<Timestamp>();
            let mut required = vec![
                "collaborationId",
                "workspaceAId",
                "workspaceBId",
                "state",
                "proposedByWorkspaceId",
                "proposedByPersonId",
                "createdAt",
                "updatedAt",
            ];
            if has_acceptance {
                required.extend(["acceptedByWorkspaceId", "acceptedByPersonId", "acceptedAt"]);
            }
            if has_revocation {
                required.extend(["revokedByWorkspaceId", "revokedByPersonId", "revokedAt"]);
            }
            json_schema!({
                "type": "object",
                "additionalProperties": false,
                "required": required,
                "properties": {
                    "collaborationId": collab_id,
                    "workspaceAId": ws_a,
                    "workspaceBId": ws_b,
                    "state": { "type": "string", "const": state_const },
                    "proposedByWorkspaceId": proposed_ws,
                    "proposedByPersonId": proposed_person,
                    "acceptedByWorkspaceId": acc_ws,
                    "acceptedByPersonId": acc_person,
                    "acceptedAt": acc_at,
                    "revokedByWorkspaceId": rev_ws,
                    "revokedByPersonId": rev_person,
                    "revokedAt": rev_at,
                    "createdAt": created_at,
                    "updatedAt": updated_at
                }
            })
        };

        let proposed = branch(generator, "proposed", false, false);
        let active = branch(generator, "active", true, false);
        let revoked_from_proposed = branch(generator, "revoked", false, true);
        let revoked_from_active = branch(generator, "revoked", true, true);
        json_schema!({
            "oneOf": [proposed, active, revoked_from_proposed, revoked_from_active]
        })
    }
}

/// Validated common seed for constructing a [`WorkspaceCollaborationView`] without fallible re-checks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CollaborationViewSeed {
    pub collaboration_id: WorkspaceCollaborationId,
    pub pair: CanonicalWorkspacePair,
    pub proposed_by_side: CollaborationSide,
    pub proposed_by_person_id: PersonId,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl WorkspaceCollaborationView {
    /// Construct a validated view in the `Proposed` state.
    #[must_use]
    pub fn proposed(seed: CollaborationViewSeed) -> Self {
        let proposed_by_workspace_id = seed.pair.workspace_for(seed.proposed_by_side).clone();
        Self {
            collaboration_id: seed.collaboration_id,
            workspace_a_id: seed.pair.workspace_a_id().clone(),
            workspace_b_id: seed.pair.workspace_b_id().clone(),
            state: WorkspaceCollaborationState::Proposed,
            proposed_by_workspace_id,
            proposed_by_person_id: seed.proposed_by_person_id,
            accepted_by_workspace_id: None,
            accepted_by_person_id: None,
            accepted_at: None,
            revoked_by_workspace_id: None,
            revoked_by_person_id: None,
            revoked_at: None,
            created_at: seed.created_at,
            updated_at: seed.updated_at,
        }
    }

    /// Construct a validated view in the `Active` state; the accepting workspace is derived as the peer.
    #[must_use]
    pub fn active(
        seed: CollaborationViewSeed,
        accepted_by_person_id: PersonId,
        accepted_at: Timestamp,
    ) -> Self {
        let proposed_by_workspace_id = seed.pair.workspace_for(seed.proposed_by_side).clone();
        let accepted_by_workspace_id = seed
            .pair
            .workspace_for(seed.proposed_by_side.peer())
            .clone();
        Self {
            collaboration_id: seed.collaboration_id,
            workspace_a_id: seed.pair.workspace_a_id().clone(),
            workspace_b_id: seed.pair.workspace_b_id().clone(),
            state: WorkspaceCollaborationState::Active,
            proposed_by_workspace_id,
            proposed_by_person_id: seed.proposed_by_person_id,
            accepted_by_workspace_id: Some(accepted_by_workspace_id),
            accepted_by_person_id: Some(accepted_by_person_id),
            accepted_at: Some(accepted_at),
            revoked_by_workspace_id: None,
            revoked_by_person_id: None,
            revoked_at: None,
            created_at: seed.created_at,
            updated_at: seed.updated_at,
        }
    }

    /// Construct a validated view in the `Revoked` state (revoked either from `Proposed` or `Active`).
    #[must_use]
    pub fn revoked(
        seed: CollaborationViewSeed,
        accepted: Option<(PersonId, Timestamp)>,
        revoked_by_side: CollaborationSide,
        revoked_by_person_id: PersonId,
        revoked_at: Timestamp,
    ) -> Self {
        let proposed_by_workspace_id = seed.pair.workspace_for(seed.proposed_by_side).clone();
        let (accepted_by_workspace_id, accepted_by_person_id, accepted_at) = match accepted {
            Some((person_id, at)) => (
                Some(
                    seed.pair
                        .workspace_for(seed.proposed_by_side.peer())
                        .clone(),
                ),
                Some(person_id),
                Some(at),
            ),
            None => (None, None, None),
        };
        let revoked_by_workspace_id = seed.pair.workspace_for(revoked_by_side).clone();
        Self {
            collaboration_id: seed.collaboration_id,
            workspace_a_id: seed.pair.workspace_a_id().clone(),
            workspace_b_id: seed.pair.workspace_b_id().clone(),
            state: WorkspaceCollaborationState::Revoked,
            proposed_by_workspace_id,
            proposed_by_person_id: seed.proposed_by_person_id,
            accepted_by_workspace_id,
            accepted_by_person_id,
            accepted_at,
            revoked_by_workspace_id: Some(revoked_by_workspace_id),
            revoked_by_person_id: Some(revoked_by_person_id),
            revoked_at: Some(revoked_at),
            created_at: seed.created_at,
            updated_at: seed.updated_at,
        }
    }

    #[must_use]
    pub fn collaboration_id(&self) -> &WorkspaceCollaborationId {
        &self.collaboration_id
    }

    #[must_use]
    pub fn workspace_a_id(&self) -> &WorkspaceId {
        &self.workspace_a_id
    }

    #[must_use]
    pub fn workspace_b_id(&self) -> &WorkspaceId {
        &self.workspace_b_id
    }

    #[must_use]
    pub fn state(&self) -> WorkspaceCollaborationState {
        self.state
    }

    #[must_use]
    pub fn proposed_by_workspace_id(&self) -> &WorkspaceId {
        &self.proposed_by_workspace_id
    }

    #[must_use]
    pub fn proposed_by_person_id(&self) -> &PersonId {
        &self.proposed_by_person_id
    }

    #[must_use]
    pub fn accepted_by_workspace_id(&self) -> Option<&WorkspaceId> {
        self.accepted_by_workspace_id.as_ref()
    }

    #[must_use]
    pub fn accepted_by_person_id(&self) -> Option<&PersonId> {
        self.accepted_by_person_id.as_ref()
    }

    #[must_use]
    pub fn accepted_at(&self) -> Option<Timestamp> {
        self.accepted_at
    }

    #[must_use]
    pub fn revoked_by_workspace_id(&self) -> Option<&WorkspaceId> {
        self.revoked_by_workspace_id.as_ref()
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

impl TryFrom<WorkspaceCollaborationViewParts> for WorkspaceCollaborationView {
    type Error = WorkspaceCollaborationViewError;

    fn try_from(parts: WorkspaceCollaborationViewParts) -> Result<Self, Self::Error> {
        let pair =
            CanonicalWorkspacePair::from_ordered(parts.workspace_a_id, parts.workspace_b_id)?;
        if !pair.contains(&parts.proposed_by_workspace_id) {
            return Err(WorkspaceCollaborationViewError::ProposerNotInPair);
        }

        let has_acceptance = match (
            &parts.accepted_by_workspace_id,
            &parts.accepted_by_person_id,
            parts.accepted_at,
        ) {
            (Some(accepted_ws), Some(_), Some(_)) => {
                if !pair.contains(accepted_ws) {
                    return Err(WorkspaceCollaborationViewError::AcceptorNotInPair);
                }
                if accepted_ws == &parts.proposed_by_workspace_id {
                    return Err(WorkspaceCollaborationViewError::ProposerCannotSelfApprove);
                }
                true
            }
            (None, None, None) => false,
            (Some(_) | None, Some(_) | None, Some(_) | None) => {
                return Err(WorkspaceCollaborationViewError::IncompleteAcceptanceMetadata);
            }
        };

        let has_revocation = match (
            &parts.revoked_by_workspace_id,
            &parts.revoked_by_person_id,
            parts.revoked_at,
        ) {
            (Some(revoked_ws), Some(_), Some(_)) => {
                if !pair.contains(revoked_ws) {
                    return Err(WorkspaceCollaborationViewError::RevokerNotInPair);
                }
                true
            }
            (None, None, None) => false,
            (Some(_) | None, Some(_) | None, Some(_) | None) => {
                return Err(WorkspaceCollaborationViewError::IncompleteRevocationMetadata);
            }
        };

        match (parts.state, has_acceptance, has_revocation) {
            (WorkspaceCollaborationState::Proposed, false, false)
            | (WorkspaceCollaborationState::Active, true, false)
            | (WorkspaceCollaborationState::Revoked, _, true) => {}
            (WorkspaceCollaborationState::Proposed, true, _) => {
                return Err(WorkspaceCollaborationViewError::ProposedCannotHaveAcceptance);
            }
            (WorkspaceCollaborationState::Proposed, false, true) => {
                return Err(WorkspaceCollaborationViewError::ProposedCannotHaveRevocation);
            }
            (WorkspaceCollaborationState::Active, false, _) => {
                return Err(WorkspaceCollaborationViewError::ActiveRequiresAcceptance);
            }
            (WorkspaceCollaborationState::Active, true, true) => {
                return Err(WorkspaceCollaborationViewError::ActiveCannotHaveRevocation);
            }
            (WorkspaceCollaborationState::Revoked, _, false) => {
                return Err(WorkspaceCollaborationViewError::RevokedRequiresRevocation);
            }
        }

        Ok(Self {
            collaboration_id: parts.collaboration_id,
            workspace_a_id: pair.workspace_a_id().clone(),
            workspace_b_id: pair.workspace_b_id().clone(),
            state: parts.state,
            proposed_by_workspace_id: parts.proposed_by_workspace_id,
            proposed_by_person_id: parts.proposed_by_person_id,
            accepted_by_workspace_id: parts.accepted_by_workspace_id,
            accepted_by_person_id: parts.accepted_by_person_id,
            accepted_at: parts.accepted_at,
            revoked_by_workspace_id: parts.revoked_by_workspace_id,
            revoked_by_person_id: parts.revoked_by_person_id,
            revoked_at: parts.revoked_at,
            created_at: parts.created_at,
            updated_at: parts.updated_at,
        })
    }
}

impl<'de> Deserialize<'de> for WorkspaceCollaborationView {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let parts = WorkspaceCollaborationViewParts::deserialize(input)?;
        Self::try_from(parts).map_err(serde::de::Error::custom)
    }
}

/// Why a decoded or constructed [`SharedThreadInvitationView`] is invalid.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SharedThreadInvitationViewError {
    #[error("a workspace cannot invite itself to its own thread")]
    SameWorkspaceNotAllowed,
}

/// Raw fields of [`SharedThreadInvitationView`] prior to host/invited distinctness validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SharedThreadInvitationViewParts {
    pub host_workspace_id: WorkspaceId,
    pub thread_id: ThreadId,
    pub invited_workspace_id: WorkspaceId,
    pub collaboration_id: WorkspaceCollaborationId,
    pub invited_by_person_id: PersonId,
    pub invited_at: Timestamp,
}

impl<'de> Deserialize<'de> for SharedThreadInvitationViewParts {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            host_workspace_id: WorkspaceId,
            thread_id: ThreadId,
            invited_workspace_id: WorkspaceId,
            collaboration_id: WorkspaceCollaborationId,
            invited_by_person_id: PersonId,
            invited_at: Timestamp,
        }

        let raw: Raw = deserialize_map_only(input, "a shared thread invitation view object")?;
        Ok(Self {
            host_workspace_id: raw.host_workspace_id,
            thread_id: raw.thread_id,
            invited_workspace_id: raw.invited_workspace_id,
            collaboration_id: raw.collaboration_id,
            invited_by_person_id: raw.invited_by_person_id,
            invited_at: raw.invited_at,
        })
    }
}

/// Wire view of one shared-thread invitation (`workspace-collaboration/R1`, `R2`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedThreadInvitationView {
    host_workspace_id: WorkspaceId,
    thread_id: ThreadId,
    invited_workspace_id: WorkspaceId,
    collaboration_id: WorkspaceCollaborationId,
    invited_by_person_id: PersonId,
    invited_at: Timestamp,
}

impl SharedThreadInvitationView {
    #[must_use]
    pub fn host_workspace_id(&self) -> &WorkspaceId {
        &self.host_workspace_id
    }

    #[must_use]
    pub fn thread_id(&self) -> &ThreadId {
        &self.thread_id
    }

    #[must_use]
    pub fn invited_workspace_id(&self) -> &WorkspaceId {
        &self.invited_workspace_id
    }

    #[must_use]
    pub fn collaboration_id(&self) -> &WorkspaceCollaborationId {
        &self.collaboration_id
    }

    #[must_use]
    pub fn invited_by_person_id(&self) -> &PersonId {
        &self.invited_by_person_id
    }

    #[must_use]
    pub fn invited_at(&self) -> Timestamp {
        self.invited_at
    }
}

impl TryFrom<SharedThreadInvitationViewParts> for SharedThreadInvitationView {
    type Error = SharedThreadInvitationViewError;

    fn try_from(parts: SharedThreadInvitationViewParts) -> Result<Self, Self::Error> {
        if parts.host_workspace_id == parts.invited_workspace_id {
            return Err(SharedThreadInvitationViewError::SameWorkspaceNotAllowed);
        }
        Ok(Self {
            host_workspace_id: parts.host_workspace_id,
            thread_id: parts.thread_id,
            invited_workspace_id: parts.invited_workspace_id,
            collaboration_id: parts.collaboration_id,
            invited_by_person_id: parts.invited_by_person_id,
            invited_at: parts.invited_at,
        })
    }
}

impl<'de> Deserialize<'de> for SharedThreadInvitationView {
    fn deserialize<Input: serde::Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        let parts = SharedThreadInvitationViewParts::deserialize(input)?;
        Self::try_from(parts).map_err(serde::de::Error::custom)
    }
}
