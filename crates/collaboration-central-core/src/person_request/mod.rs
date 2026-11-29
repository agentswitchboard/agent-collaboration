//! A person's workspace create, the person-link verifier and admission against retained floors.
mod compact_jwt;
pub(crate) mod floor_delivery;
mod refusal;
pub(crate) mod request_admission;
mod request_verifier;
#[cfg(all(test, feature = "wire-export", not(target_arch = "wasm32")))]
mod signed_claims;
mod workspace_create_request;

pub use refusal::PersonRequestRefusal;
pub use request_admission::{
    AdmissionRefusal, FloorRevision, OrganizationFloor, OrganizationFloorState, PersonFloor,
    PersonFloorState, SECOND_FACTOR_WINDOW_SECONDS,
};
pub use request_verifier::{PersonRequestPolicy, PersonRequestVerifier};
pub use workspace_create_request::{AdminOperationId, CreateWorkspaceRequest, WorkspaceName};

#[cfg(all(test, feature = "wire-export", not(target_arch = "wasm32")))]
pub(crate) use signed_claims::{
    PersonClaims, PersonTokenHeader, ProofClaims, ProofHeader, signed_claims_specimens,
};

#[cfg(test)]
#[path = "approval_digest_parity_test.rs"]
mod approval_digest_parity_test;
