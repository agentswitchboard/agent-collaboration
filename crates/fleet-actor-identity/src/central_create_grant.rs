//! Single-use central grant contract and remote-create authorization outcomes.
//!
//! Grants authorize one `RegisterFleetSession` (`SessionCreator::CentralGrant`) on its bound
//! target machine and enrollment, without ever transmitting a Parent session's secret to another
//! Mac. Parent grants also pin the Parent's exact authenticating attachment so any move,
//! reattach, or end on the Parent fences the grant inside the target registration transaction.

use central_engine_model::EngineTime;
use fleet_identity_protocol::{EnrollmentId, HarnessKind, OrganizationId, SessionCreateGrant};
use workspace_ids::{CentralSessionId, MachineId, SessionId, WorkspaceId};

/// Exact authenticating attachment of a Parent session at grant mint time.
///
/// Re-verified inside the target Mac's `RegisterFleetSession` SQL transaction so that a moved,
/// reattached, or ended Parent fences any in-flight remote create grant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParentAttachmentFence {
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
    pub agent_session_id: SessionId,
}

/// Who authorized a single-use central remote-create grant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CentralCreateGrantAuthority {
    Owner,
    ParentSession {
        parent_central_session_id: CentralSessionId,
        parent_attachment: ParentAttachmentFence,
    },
}

/// Verified binding returned when a single-use grant is atomically consumed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConsumedCentralCreateGrant {
    pub workspace_id: WorkspaceId,
    pub agent_program: HarnessKind,
    pub authority: CentralCreateGrantAuthority,
}

/// Single-use consumer for `SessionCreator::CentralGrant` during `RegisterFleetSession`.
pub trait CentralCreateGrantConsumer: Send + Sync {
    /// Atomically consume `grant` iff it exists, has not expired at `now`, and matches
    /// `(organization_id, target_machine_id, target_enrollment_id)`.
    fn consume_grant(
        &self,
        grant: &SessionCreateGrant,
        organization_id: &OrganizationId,
        target_machine_id: &MachineId,
        target_enrollment_id: &EnrollmentId,
        now: EngineTime,
    ) -> Option<ConsumedCentralCreateGrant>;
}

/// Default consumer that refuses every central create grant.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCentralCreateGrants;

impl CentralCreateGrantConsumer for NoCentralCreateGrants {
    fn consume_grant(
        &self,
        _grant: &SessionCreateGrant,
        _organization_id: &OrganizationId,
        _target_machine_id: &MachineId,
        _target_enrollment_id: &EnrollmentId,
        _now: EngineTime,
    ) -> Option<ConsumedCentralCreateGrant> {
        None
    }
}

/// Parent facts proven on the calling Mac before Central mints a remote-create grant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthenticatedRemoteCreateParent {
    pub parent_central_session_id: CentralSessionId,
    pub parent_attachment: ParentAttachmentFence,
    pub resolved_workspace_id: WorkspaceId,
}

/// Refusal reasons during pre-grant Central authorization for remote session creation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RemoteCreateAuthorizationRefusal {
    AuthenticationRequired,
    ParentNotActive,
    ParentIsDelegate,
    WorkspaceNotFound,
    WorkspaceNotActive,
    WorkspaceNotAllowed,
    WorkspaceCollaborationRequired,
}
