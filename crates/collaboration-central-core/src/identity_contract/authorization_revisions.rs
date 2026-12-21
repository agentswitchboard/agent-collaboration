//! The sign-in service pushes its latest fence revisions; central keeps them
//! as floors and acknowledges the revision it retains after commit (r3 §5).
use fleet_identity_protocol::OrganizationId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Only the private sign-in-to-central link exposes this operation.
pub const AUTHORIZATION_REVISIONS_ROUTE: &str = "/internal/organization-authorization-revisions";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OrganizationFenceState {
    Active,
    Stopped,
    Deleted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum PersonFenceState {
    Active,
    Inactive,
}

pub use fleet_contracts::PermissionPolicyDigest;
pub use fleet_signin::{FenceRevision, FenceRevisionError};

/// A sign-in person or subject identity (UUIDv7).
pub type FencePersonId = message_board::RecordId;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum AuthorizationRevision {
    Organization {
        organization_id: OrganizationId,
        revision: FenceRevision,
        state: OrganizationFenceState,
        permission_policy_digest: PermissionPolicyDigest,
    },
    Person {
        organization_id: OrganizationId,
        person_id: FencePersonId,
        subject_id: FencePersonId,
        revision: FenceRevision,
        state: PersonFenceState,
    },
}

impl AuthorizationRevision {
    #[must_use]
    pub fn organization_id(&self) -> &OrganizationId {
        match self {
            Self::Organization {
                organization_id, ..
            }
            | Self::Person {
                organization_id, ..
            } => organization_id,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct AuthorizationRevisionAcknowledgement {
    /// The floor central retains after the commit; may exceed the sent revision.
    pub acknowledged_revision: FenceRevision,
}
