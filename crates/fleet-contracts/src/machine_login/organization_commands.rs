use super::PersonId;
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use message_board::RecordId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Permission required for the private machine revocation command.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum RevokePermission {
    #[serde(rename = "machine:revoke")]
    MachineRevoke,
}

impl RevokePermission {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MachineRevoke => "machine:revoke",
        }
    }
}

/// The actor and request already admitted for the owning revoke operation.
pub struct AdmittedRevoke {
    pub actor: PersonId,
    pub audit_key: RevocationAuditKey,
    pub permission: RevokePermission,
}

/// The request a revocation's audit records are keyed by. Every other
/// enrollment transition keys its records by an id central or sign-in minted;
/// a person's own operation id is kept apart from them by its prefix.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RevocationAuditKey {
    /// Sign-in's fresh proof id for a signed admin request.
    SignedRequest(RecordId),
    /// The operation id the person chose on their person link.
    PersonLinkOperation(RecordId),
}

impl RevocationAuditKey {
    /// The originating part of each audit record's request id.
    #[must_use]
    pub fn originating(&self) -> String {
        match self {
            Self::SignedRequest(proof) => proof.as_str().to_owned(),
            Self::PersonLinkOperation(operation) => format!("personLink:{}", operation.as_str()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AllowanceState {
    Active,
    Withdrawn,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum EnrollmentRevocationReason {
    Owner {},
    Superseded {},
}

/// Maximum time since second factor for a machine authorization change.
pub const PERSON_SECOND_FACTOR_WINDOW_SECONDS: i64 = 3_600;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct RevokeMachineEnrollmentRequest {
    pub organization_id: OrganizationId,
    pub enrollment_id: EnrollmentId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "result", rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum MachineEnrollmentRevocationResult {
    Revoked {},
    NotFound {},
    AlreadyEnded {},
    Refused {
        reason: MachineEnrollmentRevocationRefusal,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum MachineEnrollmentRevocationRefusal {
    NotPermitted,
    FactorNotRecent,
}
