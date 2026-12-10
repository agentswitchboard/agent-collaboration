//! Verified principals for other crates' tests. Enabled only by the `test-support` feature,
//! which appears only in dev-dependencies.

use std::collections::BTreeSet;

use workspace_ids::{PersonId, TicketAuthoritySyncId, TicketSigningKeyId, WorkspaceId};

use crate::authority_mint::{PrincipalMintError, VerifiedReadProof, mint_verified_principal};
use crate::read_principal::{
    AdmittedTicketBinding, AuthorizedWorkspaceGrant, TicketAuthorityFloors, TicketFence,
    VerifiedReadPrincipal, WorkspaceSessionPermission,
};

/// The feed session [`fixture_ticket_binding`] tickets were admitted under. A release gate a
/// test makes ready with this epoch releases those reads.
pub const FIXTURE_FEED_EPOCH: &str = "019f0000-0000-7000-8000-00000000fe01";
/// The signing key [`fixture_ticket_binding`] tickets were signed with.
pub const FIXTURE_TICKET_KID: &str = "019f0000-0000-7000-8000-00000000fe02";

/// The feed session id fixture tickets were admitted under.
#[must_use]
#[expect(clippy::expect_used, reason = "a fixed canonical UUIDv7 literal")]
pub fn fixture_feed_epoch() -> TicketAuthoritySyncId {
    FIXTURE_FEED_EPOCH
        .parse()
        .expect("the fixture epoch is a canonical UUIDv7")
}

/// A binding for a ticket signed by the fixture key, admitted under the fixture feed session,
/// that never expires on any clock a test sets.
#[must_use]
#[expect(clippy::expect_used, reason = "a fixed canonical UUIDv7 literal")]
pub fn fixture_ticket_binding() -> AdmittedTicketBinding {
    AdmittedTicketBinding {
        kid: FIXTURE_TICKET_KID
            .parse()
            .expect("the fixture kid is a canonical UUIDv7"),
        expires_at_ms: u64::MAX,
        feed_epoch: fixture_feed_epoch(),
    }
}

/// A binding with every value chosen by the test.
#[must_use]
pub fn ticket_binding(
    kid: TicketSigningKeyId,
    expires_at_ms: u64,
    feed_epoch: TicketAuthoritySyncId,
) -> AdmittedTicketBinding {
    AdmittedTicketBinding {
        kid,
        expires_at_ms,
        feed_epoch,
    }
}

/// A read grant for one workspace at the given fences.
#[must_use]
pub fn read_grant(
    workspace_id: WorkspaceId,
    workspace_auth_epoch: u64,
    allowance_generation: u64,
) -> AuthorizedWorkspaceGrant {
    AuthorizedWorkspaceGrant {
        workspace_id,
        permissions: BTreeSet::from([WorkspaceSessionPermission::ReadSessions]),
        workspace_auth_epoch,
        allowance_generation,
    }
}

/// A read-and-drive grant for one workspace at the given fences (D43, M4).
#[must_use]
pub fn drive_grant(
    workspace_id: WorkspaceId,
    workspace_auth_epoch: u64,
    allowance_generation: u64,
) -> AuthorizedWorkspaceGrant {
    AuthorizedWorkspaceGrant {
        workspace_id,
        permissions: BTreeSet::from([
            WorkspaceSessionPermission::ReadSessions,
            WorkspaceSessionPermission::DriveSessions,
        ]),
        workspace_auth_epoch,
        allowance_generation,
    }
}

/// A drive-only grant for one workspace: it may drive but not read (D43, R76).
#[must_use]
pub fn drive_only_grant(
    workspace_id: WorkspaceId,
    workspace_auth_epoch: u64,
    allowance_generation: u64,
) -> AuthorizedWorkspaceGrant {
    AuthorizedWorkspaceGrant {
        workspace_id,
        permissions: BTreeSet::from([WorkspaceSessionPermission::DriveSessions]),
        workspace_auth_epoch,
        allowance_generation,
    }
}

/// A person reading through a workspace ticket admitted under [`fixture_ticket_binding`].
///
/// # Errors
///
/// Refuses grants that could not have been issued (none, a workspace twice, no permission).
pub fn workspace_ticket_reader(
    person_id: PersonId,
    floors: TicketAuthorityFloors,
    grants: Vec<AuthorizedWorkspaceGrant>,
) -> Result<VerifiedReadPrincipal, PrincipalMintError> {
    bound_workspace_ticket_reader(person_id, floors, fixture_ticket_binding(), grants)
}

/// A person reading through a workspace ticket admitted under the given binding.
///
/// # Errors
///
/// Refuses grants that could not have been issued (none, a workspace twice, no permission).
pub fn bound_workspace_ticket_reader(
    person_id: PersonId,
    floors: TicketAuthorityFloors,
    binding: AdmittedTicketBinding,
    grants: Vec<AuthorizedWorkspaceGrant>,
) -> Result<VerifiedReadPrincipal, PrincipalMintError> {
    mint_verified_principal(
        person_id,
        VerifiedReadProof::WorkspaceTicket {
            ticket: TicketFence { floors, binding },
            grants,
        },
    )
}

/// The local owner of this Mac without a workspace ticket.
///
/// # Errors
///
/// None in practice: a local owner proof carries no grants to refuse.
pub fn local_owner_reader(
    person_id: PersonId,
) -> Result<VerifiedReadPrincipal, PrincipalMintError> {
    mint_verified_principal(person_id, VerifiedReadProof::LocalOwner)
}
