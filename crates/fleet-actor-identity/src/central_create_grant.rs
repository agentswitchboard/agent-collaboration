//! Single-use central grant contract and remote-create authorization outcomes.
//!
//! Grants authorize one `RegisterFleetSession` (`SessionCreator::CentralGrant`) on its bound
//! target machine and enrollment, without ever transmitting a Parent session's secret to another
//! Mac. Parent grants also pin the Parent's exact authenticating attachment so any move,
//! reattach, or end on the Parent fences the grant inside the target registration transaction.

use fleet_identity_protocol::{AttachmentGeneration, EnrollmentId, UnixMillis};
use fleet_machine_login::AllowanceGeneration;
use std::sync::{Arc, Mutex};
use workspace_ids::{CentralSessionId, MachineId, PersonId, SessionId, WorkspaceId};
use workspace_model::workspace_membership::MembershipGeneration;

/// Exact committed registration recorded once a consumed `CentralGrant` commits
/// inside `RegisterFleetSession`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettledRemoteCreateGrant {
    pub central_session_id: CentralSessionId,
    pub target_machine_id: MachineId,
    pub agent_session_id: SessionId,
}

/// Single-shot settlement slot shared between a pending grant guard and the
/// `RegisterFleetSession` path that consumes it.
///
/// Populated ONLY after the organization SQL transaction commits.
#[derive(Clone, Debug, Default)]
pub struct PendingGrantSettlementRecorder {
    slot: Arc<Mutex<Option<SettledRemoteCreateGrant>>>,
}

impl PendingGrantSettlementRecorder {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn record_committed(&self, settled: SettledRemoteCreateGrant) {
        let mut slot = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(settled);
        }
    }

    #[must_use]
    pub fn verify(
        &self,
        central_session_id: &CentralSessionId,
        target_machine_id: &MachineId,
        agent_session_id: &SessionId,
    ) -> bool {
        let slot = self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        matches!(
            slot.as_ref(),
            Some(settled)
                if &settled.central_session_id == central_session_id
                    && &settled.target_machine_id == target_machine_id
                    && &settled.agent_session_id == agent_session_id
        )
    }
}

/// Exact authenticating attachment of a Parent session at grant mint time.
///
/// Re-verified inside the target Mac's `RegisterFleetSession` SQL transaction so that a moved,
/// reattached, or ended Parent fences any in-flight remote create grant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParentAttachmentFence {
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
    pub agent_session_id: SessionId,
    pub attachment_generation: AttachmentGeneration,
}

/// The signed-in Owner a remote-create grant was minted for, and the standing
/// it was minted under (`workspace-collaboration/DEL-04`, D8). The target's
/// registration re-reads every part inside its own transaction: the same
/// active membership incarnation with `UseMachines`, the same live
/// organization and person floors, a deadline not yet passed, and the same
/// allowance incarnation of the target machine into the workspace.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerCreateWitness {
    pub person_id: PersonId,
    pub membership_generation: MembershipGeneration,
    pub organization_revision: i64,
    pub person_revision: i64,
    pub valid_until_ms: UnixMillis,
    pub allowance_generation: AllowanceGeneration,
}

/// The signed-in Person's half of an [`OwnerCreateWitness`], known at the
/// Person link before Central reads the workspace and the machine.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerCreateCaller {
    pub person_id: PersonId,
    pub organization_revision: i64,
    pub person_revision: i64,
    pub valid_until_ms: UnixMillis,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GrantedSessionKind {
    Ordinary,
    Delegate,
}

impl GrantedSessionKind {
    pub(crate) fn matches(self, proposed: &fleet_identity_protocol::SessionKind) -> bool {
        use fleet_identity_protocol::SessionKind;
        matches!(
            (self, proposed),
            (Self::Ordinary, SessionKind::Ordinary {})
                | (Self::Delegate, SessionKind::Delegate { .. })
        )
    }
}

/// Who authorized a single-use central remote-create grant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CentralCreateGrantAuthority {
    Owner(OwnerCreateWitness),
    ParentSession {
        requested_kind: GrantedSessionKind,
        parent_central_session_id: CentralSessionId,
        parent_attachment: ParentAttachmentFence,
    },
}

/// Parent facts proven on the calling Mac before Central mints a remote-create grant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthenticatedRemoteCreateParent {
    pub target_machine_label: fleet_machine_login::MachineLabel,
    pub target_enrollment_id: EnrollmentId,
    pub parent_central_session_id: CentralSessionId,
    pub parent_attachment: ParentAttachmentFence,
    pub resolved_workspace_id: WorkspaceId,
}

/// Refusal reasons during pre-grant Central authorization for remote session creation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RemoteCreateAuthorizationRefusal {
    AuthenticationRequired,
    /// The Owner is not an active member of the workspace with `UseMachines`.
    NotPermitted,
    ParentNotActive,
    CreatorNotAllowed,
    WorkspaceNotFound,
    WorkspaceNotActive,
    WorkspaceNotAllowed,
    CrossWorkspaceDelegateDenied,
    MachineOwnerNotMember,
    MachineOffline,
}
