//! Pure, sans-IO workspace-capability ticket v1 codec, key-set validation and
//! authority binding (Track 1 §1.1–§1.3).
//!
//! This crate depends on neither `fleet-runtime-ports` nor any host runtime so
//! Central, Router, and the daemon can share one strict decoding and authority
//! contract. Callers complete [`PendingTicketVerification`] with their own
//! empty-context ML-DSA-65 verification port.
#![forbid(unsafe_code)]

mod identifiers;
mod key_set;
mod ticket;
mod verify;

pub use identifiers::{
    InvalidPermissions, InvalidUuidV7, MachineId, OrganizationId, PersonId, TicketId, TicketKeyId,
    WorkspaceId, WorkspacePermissions,
};
pub use key_set::{
    KeyAlgorithm, KeyPurpose, KeyState, KeyValidationStatus, TicketKeyEntry, TicketKeySetError,
    ValidatedTicketKey, ValidatedTicketKeySet,
};
pub use ticket::{
    CLOCK_SKEW_MS, MAX_SWITCHBOARD_TICKET_BYTES, MAX_TICKET_TTL_MS, MAX_WORKSPACE_GRANTS,
    MIN_WORKSPACE_GRANTS, ML_DSA_65_PUBLIC_KEY_BYTES, ML_DSA_65_SIGNATURE_BYTES,
    TICKET_ALG_ML_DSA_65, TICKET_FORMAT_VERSION_V1, TICKET_V1_SIGNED_PREFIX, TicketAlgorithm,
    TicketBody, TicketBuildError, WorkspaceGrant,
};
pub use verify::{
    AuthorityContext, AuthorityScope, MemberPersonLookup, PendingTicketVerification,
    SignatureCheckOutcome, TicketVerificationError, TicketVerifyWithError,
    VerifiedWorkspaceCapabilityTicket, prepare_ticket_verification, verify_ticket_with,
};
