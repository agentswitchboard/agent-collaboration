//! Ticket v1 wire layout and canonical body encoding (Track 1 §1.1).

use crate::identifiers::{
    MachineId, OrganizationId, PersonId, TicketId, TicketKeyId, WorkspaceId, WorkspacePermissions,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// Ticket format version byte (`0x01`).
pub const TICKET_FORMAT_VERSION_V1: u8 = 0x01;
/// Ticket signature algorithm byte for ML-DSA-65 (`0x01`, only value in v1).
pub const TICKET_ALG_ML_DSA_65: u8 = 0x01;
/// Domain-separation prefix prepended to the ticket body before signing or verifying.
pub const TICKET_V1_SIGNED_PREFIX: &[u8] = b"switchboard/workspace-capability-ticket/v1\0";
/// Maximum encoded ticket token length enforced before decoding (Track 1 §1.2, §2).
pub const MAX_SWITCHBOARD_TICKET_BYTES: usize = 16_384;
/// Minimum number of workspace grants in a v1 ticket.
pub const MIN_WORKSPACE_GRANTS: usize = 1;
/// Maximum number of workspace grants in a v1 ticket.
pub const MAX_WORKSPACE_GRANTS: usize = 160;
/// Raw FIPS 204 ML-DSA-65 public key length in bytes.
pub const ML_DSA_65_PUBLIC_KEY_BYTES: usize = 1_952;
/// Raw FIPS 204 ML-DSA-65 signature length in bytes.
pub const ML_DSA_65_SIGNATURE_BYTES: usize = 3_309;
/// Allowed clock skew in milliseconds (30 seconds).
pub const CLOCK_SKEW_MS: u64 = 30_000;
/// Maximum ticket lifetime in milliseconds (300 seconds).
pub const MAX_TICKET_TTL_MS: u64 = 300_000;

pub(crate) const MIN_DECODED_HEADER_BYTES: usize = 120;
pub(crate) const FIXED_HEADER_BYTES: usize = 116;
pub(crate) const GRANT_WIRE_BYTES: usize = 33;
pub(crate) const SESSION_GRANT_COUNT_BYTES: usize = 2;
pub(crate) const FIXED_BODY_OVERHEAD_BYTES: usize = FIXED_HEADER_BYTES + SESSION_GRANT_COUNT_BYTES;

/// Signature algorithm carried by a v1 ticket header.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum TicketAlgorithm {
    MlDsa65,
}

impl TicketAlgorithm {
    #[must_use]
    pub const fn as_wire_byte(self) -> u8 {
        match self {
            Self::MlDsa65 => TICKET_ALG_ML_DSA_65,
        }
    }

    pub const fn from_wire_byte(byte: u8) -> Option<Self> {
        match byte {
            TICKET_ALG_ML_DSA_65 => Some(Self::MlDsa65),
            _ => None,
        }
    }
}

/// One workspace grant carried in a v1 ticket body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkspaceGrant {
    pub workspace_id: WorkspaceId,
    pub permissions: WorkspacePermissions,
    pub workspace_auth_epoch: u64,
    pub allowance_generation: u64,
}

/// Refusal when constructing an invalid [`TicketBody`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum TicketBuildError {
    #[error("workspace grant count {count} must be within 1..=160")]
    InvalidGrantCount { count: usize },
    #[error("workspace grants must be strictly ascending by workspace_id without duplicates")]
    UnsortedOrDuplicateGrants,
    #[error("ticket expires_at_ms must be strictly greater than issued_at_ms")]
    InvalidTimeOrder,
    #[error("ticket lifetime exceeds MAX_TICKET_TTL_MS (300,000 ms)")]
    TtlExceedsMaximum,
}

/// Validated v1 workspace-capability ticket body (everything signed under
/// [`TICKET_V1_SIGNED_PREFIX`]).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TicketBody {
    algorithm: TicketAlgorithm,
    kid: TicketKeyId,
    ticket_id: TicketId,
    organization_id: OrganizationId,
    person_id: PersonId,
    machine_id: MachineId,
    issued_at_ms: u64,
    expires_at_ms: u64,
    organization_revision: i64,
    person_revision: i64,
    grants: Vec<WorkspaceGrant>,
}

impl TicketBody {
    /// Builds a validated v1 ticket body.
    #[expect(
        clippy::too_many_arguments,
        reason = "Track 1 §1.1 defines every fixed-width field of a v1 ticket body explicitly"
    )]
    pub fn try_new(
        kid: TicketKeyId,
        ticket_id: TicketId,
        organization_id: OrganizationId,
        person_id: PersonId,
        machine_id: MachineId,
        issued_at_ms: u64,
        expires_at_ms: u64,
        organization_revision: i64,
        person_revision: i64,
        grants: Vec<WorkspaceGrant>,
    ) -> Result<Self, TicketBuildError> {
        if !(MIN_WORKSPACE_GRANTS..=MAX_WORKSPACE_GRANTS).contains(&grants.len()) {
            return Err(TicketBuildError::InvalidGrantCount {
                count: grants.len(),
            });
        }
        let mut previous: Option<WorkspaceId> = None;
        for grant in &grants {
            if let Some(prev) = previous
                && prev >= grant.workspace_id
            {
                return Err(TicketBuildError::UnsortedOrDuplicateGrants);
            }
            previous = Some(grant.workspace_id);
        }
        let Some(ttl_ms) = expires_at_ms.checked_sub(issued_at_ms) else {
            return Err(TicketBuildError::InvalidTimeOrder);
        };
        if ttl_ms == 0 {
            return Err(TicketBuildError::InvalidTimeOrder);
        }
        if ttl_ms > MAX_TICKET_TTL_MS {
            return Err(TicketBuildError::TtlExceedsMaximum);
        }
        Ok(Self {
            algorithm: TicketAlgorithm::MlDsa65,
            kid,
            ticket_id,
            organization_id,
            person_id,
            machine_id,
            issued_at_ms,
            expires_at_ms,
            organization_revision,
            person_revision,
            grants,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Track 1 §1.1 defines every fixed-width field of a v1 ticket body explicitly"
    )]
    pub(crate) fn from_verified_parts(
        algorithm: TicketAlgorithm,
        kid: TicketKeyId,
        ticket_id: TicketId,
        organization_id: OrganizationId,
        person_id: PersonId,
        machine_id: MachineId,
        issued_at_ms: u64,
        expires_at_ms: u64,
        organization_revision: i64,
        person_revision: i64,
        grants: Vec<WorkspaceGrant>,
    ) -> Self {
        Self {
            algorithm,
            kid,
            ticket_id,
            organization_id,
            person_id,
            machine_id,
            issued_at_ms,
            expires_at_ms,
            organization_revision,
            person_revision,
            grants,
        }
    }

    #[must_use]
    pub const fn algorithm(&self) -> TicketAlgorithm {
        self.algorithm
    }

    #[must_use]
    pub const fn kid(&self) -> TicketKeyId {
        self.kid
    }

    #[must_use]
    pub const fn ticket_id(&self) -> TicketId {
        self.ticket_id
    }

    #[must_use]
    pub const fn organization_id(&self) -> OrganizationId {
        self.organization_id
    }

    #[must_use]
    pub const fn person_id(&self) -> PersonId {
        self.person_id
    }

    #[must_use]
    pub const fn machine_id(&self) -> MachineId {
        self.machine_id
    }

    #[must_use]
    pub const fn issued_at_ms(&self) -> u64 {
        self.issued_at_ms
    }

    #[must_use]
    pub const fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    #[must_use]
    pub const fn organization_revision(&self) -> i64 {
        self.organization_revision
    }

    #[must_use]
    pub const fn person_revision(&self) -> i64 {
        self.person_revision
    }

    #[must_use]
    pub fn grants(&self) -> &[WorkspaceGrant] {
        &self.grants
    }

    /// Encodes the fixed-width binary v1 ticket body (Track 1 §1.1).
    #[must_use]
    pub fn encode_body(&self) -> Vec<u8> {
        let workspace_count = u16::try_from(self.grants.len()).unwrap_or(0);
        let capacity = FIXED_BODY_OVERHEAD_BYTES + self.grants.len() * GRANT_WIRE_BYTES;
        let mut out = Vec::with_capacity(capacity);
        out.push(TICKET_FORMAT_VERSION_V1);
        out.push(self.algorithm.as_wire_byte());
        out.extend_from_slice(self.kid.as_bytes());
        out.extend_from_slice(self.ticket_id.as_bytes());
        out.extend_from_slice(self.organization_id.as_bytes());
        out.extend_from_slice(self.person_id.as_bytes());
        out.extend_from_slice(self.machine_id.as_bytes());
        out.extend_from_slice(&self.issued_at_ms.to_be_bytes());
        out.extend_from_slice(&self.expires_at_ms.to_be_bytes());
        out.extend_from_slice(&self.organization_revision.to_be_bytes());
        out.extend_from_slice(&self.person_revision.to_be_bytes());
        out.extend_from_slice(&workspace_count.to_be_bytes());
        for grant in &self.grants {
            out.extend_from_slice(grant.workspace_id.as_bytes());
            out.push(grant.permissions.as_byte());
            out.extend_from_slice(&grant.workspace_auth_epoch.to_be_bytes());
            out.extend_from_slice(&grant.allowance_generation.to_be_bytes());
        }
        // `session_grant_count` is always 0 in M3 (Track 1 §1.1).
        out.extend_from_slice(&0_u16.to_be_bytes());
        out
    }

    /// Builds the exact domain-prefixed signed message:
    /// `b"switchboard/workspace-capability-ticket/v1\0" ‖ body`.
    #[must_use]
    pub fn signed_message(&self) -> Vec<u8> {
        let body = self.encode_body();
        let mut message = Vec::with_capacity(TICKET_V1_SIGNED_PREFIX.len() + body.len());
        message.extend_from_slice(TICKET_V1_SIGNED_PREFIX);
        message.extend_from_slice(&body);
        message
    }

    /// Encodes `body ‖ signature` as canonical unpadded base64url.
    #[must_use]
    pub fn encode_signed_token(&self, signature: &[u8; ML_DSA_65_SIGNATURE_BYTES]) -> String {
        let mut wire = self.encode_body();
        wire.reserve_exact(ML_DSA_65_SIGNATURE_BYTES);
        wire.extend_from_slice(signature);
        URL_SAFE_NO_PAD.encode(&wire)
    }
}

#[cfg(test)]
#[path = "ticket_test.rs"]
mod tests;
