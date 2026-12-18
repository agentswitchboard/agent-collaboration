//! The Mac's receiver of Central's ticket authority feed and its bridge to the session read
//! release barrier (`sessions/DEL-23`, R58).
//!
//! One [`TicketAuthorityGate`] owns the applied feed (fleet-signin's [`TicketAuthorityFeed`])
//! and the read service's [`RevocationGate`]. Every frame it applies is mirrored into the gate
//! under the same lock admission takes, so a read admitted against the feed is released only
//! while the gate still agrees: fenced from the moment a session begins, cut on any loss,
//! resync or refusal, ready again only in the new session, and cut at once by every floor
//! advance and every key removal. The Router attaches it to its machine link through
//! [`switchboard_central_link::ticket_authority_lane::TicketAuthoritySink`].
//!
//! [`TicketAuthorityFeed`]: fleet_signin::ticket_authority::TicketAuthorityFeed
//! [`RevocationGate`]: switchboard_session_read_service::RevocationGate

mod ml_dsa_65;
mod ticket_authority_gate;

pub use fleet_signin::ticket_authority::{FeedBinding, TicketAdmissionRefusal};
pub use ml_dsa_65::MacMlDsa65Verifier;
pub use ticket_authority_gate::{AuthorityChange, AuthorityObserver, TicketAuthorityGate};

/// The local owner proof the Host issues over its operator socket and the session endpoint
/// verifies (`pq-cryptography/R10`), re-exported so the Router's assembly takes it from the
/// crate it already composes.
pub use fleet_signin::local_owner_proof::{
    IssuedLocalOwnerProof, LocalOwnerProofAuthority, LocalOwnerProofIssuer,
    LocalOwnerProofRandomnessError, LocalOwnerProofRefusal, LocalOwnerProofVerifier,
    VerifiedLocalOwnerProof,
};
