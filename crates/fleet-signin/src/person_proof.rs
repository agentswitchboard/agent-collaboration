//! The shared cryptographic person proof; organization transactions own application.

mod admission;
mod compact_jwt;
mod link_attachment;
mod link_token;
mod second_factor;
pub use second_factor::{
    PASSKEY_SECOND_FACTOR_METHOD, SecondFactorMethod,
    TICKET_KEY_LIFECYCLE_FRESH_PASSKEY_WINDOW_SECONDS,
};
mod refusal;
pub use link_attachment::PersonSocketAttachment;
#[cfg(all(feature = "wire-export", not(target_arch = "wasm32")))]
pub use link_token::PersonLinkClaims;
pub use link_token::{
    CheckedPersonLink, PersonClientType, PersonLinkExpectation, PersonLinkFacts,
    PersonLinkSecondFactor, PersonLinkTokenId,
};
mod signed_claims;
mod verifier;

pub use admission::{
    AdmissionRefusal, AdmittedRequest, FloorRevision, OrganizationFloor, OrganizationFloorState,
    PersonAdmissionFacts, PersonFloor, PersonFloorState, SECOND_FACTOR_WINDOW_SECONDS,
    admission_before_person, decide_admission, request_time_refusal,
};
pub use compact_jwt::{sha256_url, sha512_url, uuid_v7};
pub use refusal::PersonRequestRefusal;
#[cfg(all(feature = "wire-export", not(target_arch = "wasm32")))]
pub use signed_claims::{PersonClaims, PersonTokenHeader, ProofClaims, ProofHeader};
pub use verifier::{
    CheckedPersonProof, PersonProofFacts, PersonProofVerifier, PersonRequestPolicy,
    in_request_window,
};
