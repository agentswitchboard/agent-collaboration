//! The organization's stamp and configured issuer trust.
#![forbid(unsafe_code)]

mod approval_person_admission;
pub mod approval_person_commands;
pub mod authorization_floor_store;
mod fleet_permission;
pub mod person_link_token_store;
pub mod person_proof_store;

pub use approval_person_admission::{
    AdmittedApprovalCommand, AdmittedApprovalFacts, AdmittedApprovalPersonOperation,
    ApprovalPersonAdmission, ApprovalPersonTransaction, RetainedDecisionRequest,
    VerifiedApprovalDecideRetry, admit_person_link_approval,
};
pub use fleet_permission::FleetPermission;

mod fence_revision;
pub use fence_revision::{FenceRevision, FenceRevisionError};
pub mod person_proof;

mod issuer_key_cache;
mod issuer_key_resolution;
mod issuer_signature_verifier;
pub mod machine_token;
pub mod mcp_connect_grant_token;
pub mod mcp_portal_token;
#[cfg(test)]
mod mcp_token_fixtures;
mod mcp_token_wire;
pub mod organization_authority;

#[cfg(feature = "test-support")]
pub use issuer_key_cache::IssuerCacheOperation;
pub use issuer_key_cache::IssuerKeyCache;
pub use issuer_signature_verifier::IssuerSignatureVerifier;

mod stamp_standing_cache;
pub use stamp_standing_cache::{StampStanding, StandingCache};

pub mod organization_change;
pub mod revocation_log;
pub mod stamp_store;
pub mod ticket_authority;

/// The read principals a verified local owner proof grants (`mac-cutover/DEL-15`).
#[cfg(not(target_arch = "wasm32"))]
pub mod local_owner_principal;
/// The Mac's local owner proof (`pq-cryptography/R10`). Native only: Central's Worker build of
/// this crate never issues or verifies one.
#[cfg(not(target_arch = "wasm32"))]
pub mod local_owner_proof;

mod stamp_signin_service;
pub use stamp_signin_service::{
    OrganizationProvisioningOutcome, OrganizationRosterRecorder, SignInService, StampVerification,
    StoredStampVerificationFailure,
};
