//! The machine link's session approval call (`initiative/D119`, P1). A Mac
//! raises a `session_admission` or `session_full_access` approval for its own
//! enrolled owner to decide, reads one back, and uses a full-access approval
//! once. The machine and enrollment always come from the authenticated link.
//! A `session_admission` approval is used by `RegisterFleetSession` with
//! `SessionCreator::SessionAdmissionApproval`, never here.

use crate::person_link_rpc::person_wire_codec::{person_wire_record, person_wire_union};
use crate::person_link_rpc::{SessionActionApprovalRecord, SessionFullAccessTarget};
use fleet_identity_protocol::{EnrollmentId, HarnessKind, OrganizationId};
use fleet_rpc::{Envelope, IndependentReplyRpc, Rpc};
use workspace_ids::{
    CentralSessionId, MachineId, PersonId, RequestId, SessionApprovalId, SessionId, WorkspaceId,
};
use workspace_model::Timestamp;
use workspace_model::workspace_membership::JoinNote;

/// Central allows 24 hours from the request to decide and use a session approval.
pub const SESSION_APPROVAL_LIFETIME_SECONDS: i64 = 86_400;

person_wire_record! {
    /// Exact enrolled Mac that can be woken for a committed session admission.
    pub struct SessionAdmissionApprovedTarget {
        pub organization_id: OrganizationId,
        pub machine_id: MachineId,
        pub enrollment_id: EnrollmentId,
    }
}

person_wire_record! {
    /// Wakes the Mac to read the approval from Central.
    pub struct SessionAdmissionApproved {
        pub approval_id: SessionApprovalId,
    }
}

person_wire_union! {
    tag = "result";
    /// Acknowledges receipt of the wake.
    pub enum SessionAdmissionApprovedReply {
        Received {},
    }
}

pub struct SessionAdmissionApprovedRpc;

impl IndependentReplyRpc for SessionAdmissionApprovedRpc {}

impl Rpc for SessionAdmissionApprovedRpc {
    type Target = SessionAdmissionApprovedTarget;
    type Request = SessionAdmissionApproved;
    type Reply = SessionAdmissionApprovedReply;
}

impl crate::MacCallReply {
    pub fn session_admission_approved(
        target: SessionAdmissionApprovedTarget,
        body: SessionAdmissionApprovedReply,
    ) -> Self {
        Self::SessionAdmissionApproved(Envelope { target, body })
    }
}

/// The machine link call that carries [`SessionActionApprovalOp`].
pub struct SessionActionApprovalRpc;

impl IndependentReplyRpc for SessionActionApprovalRpc {}

impl Rpc for SessionActionApprovalRpc {
    type Target = OrganizationId;
    type Request = SessionActionApprovalOp;
    type Reply = SessionActionApprovalReply;
}

person_wire_union! {
    tag = "operation";
    /// One session approval call from an enrolled Mac.
    pub enum SessionActionApprovalOp {
        /// Ask the Mac's owner to admit one directly opened chat. Central
        /// returns Pending for a new or still waiting request. It returns
        /// Status for an unexpired, unused approval of the same chat on this
        /// enrollment when the owner's standing and pinned revisions still hold.
        RequestSessionAdmission {
            operation_id: RequestId,
            workspace_id: WorkspaceId,
            agent_session_id: SessionId,
            harness: HarnessKind,
        },
        /// Ask the Mac's owner to allow one full-access create or elevation.
        RequestSessionFullAccess {
            operation_id: RequestId,
            workspace_id: WorkspaceId,
            target: SessionFullAccessTarget,
            requested_by_session_id: Option<CentralSessionId> => "Option::deserialize",
            note: Option<JoinNote> => "Option::deserialize",
        },
        /// Read one of this machine's approvals as it stands now.
        CheckSessionActionApproval {
            approval_id: SessionApprovalId,
        },
        /// Use an approved, unused full-access approval for exactly `target`,
        /// executing in exactly `workspace_id`: the workspace the session is
        /// created in or already belongs to, which must be the one approved.
        ConsumeSessionFullAccess {
            operation_id: RequestId,
            approval_id: SessionApprovalId,
            workspace_id: WorkspaceId,
            target: SessionFullAccessTarget,
        },
    }
}

person_wire_union! {
    tag = "result";
    /// Central's answer to one `SessionActionApprovalOp`.
    pub enum SessionActionApprovalReply {
        /// A new or existing request awaits the Mac owner's decision.
        Pending { approval: Box<SessionActionApprovalRecord> },
        /// The approval as it stands now, including an approved admission
        /// returned on retry for the Mac to use in registration.
        Status { approval: Box<SessionActionApprovalRecord> },
        /// This call used the approval; it never works again.
        Consumed {
            approval_id: SessionApprovalId,
            approved_by_person_id: PersonId,
            consumed_at: Timestamp,
        },
        Refused { reason: SessionActionApprovalRefusal },
    }
}

person_wire_union! {
    tag = "kind";
    /// Why Central refused a Mac's session approval call. Every refusal leaves
    /// nothing usable behind.
    pub enum SessionActionApprovalRefusal {
        MachineNotEnrolled {},
        WorkspaceNotFound {},
        WorkspaceArchived {},
        WorkspaceNotAllowed {},
        /// The Mac's owner is not an active member with `UseMachines`.
        MachineOwnerNotMember {},
        /// The Mac's owner's Sign-in standing is not active.
        MachineOwnerStandingInactive {},
        ApprovalNotFound {},
        ApprovalNotApproved {},
        ApprovalAlreadyConsumed {},
        ApprovalTargetMismatch {},
        ApprovalExpired {},
        OperationConflict {},
    }
}

#[cfg(test)]
#[path = "session_action_approval_rpc_test.rs"]
mod tests;
