//! Person `WorkspaceMembership` calls (`workspace-collaboration/DEL-04`,
//! program design section 5): add, re-role, remove, leave, Owner self-join and
//! list the members of one workspace.

use super::PersonWorkspacePageLimit;
use super::person_wire_codec::{person_wire_record, person_wire_union};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{IndependentReplyRpc, Rpc};
use std::num::NonZeroU32;
use workspace_ids::{MembershipId, PersonId, RequestId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::workspace_membership::{MembershipAddedVia, MembershipState, WorkspaceRole};

/// The Person link call that carries [`WorkspaceMembershipRequest`].
pub struct WorkspaceMembershipRpc;

impl IndependentReplyRpc for WorkspaceMembershipRpc {}

impl Rpc for WorkspaceMembershipRpc {
    type Target = OrganizationId;
    type Request = WorkspaceMembershipRequest;
    type Reply = Box<WorkspaceMembershipReply>;
}

person_wire_union! {
    tag = "operation";
    /// One membership call on one workspace. Writes carry an `operationId`
    /// that Central keeps for 24 hours to answer an exact retry.
    pub enum WorkspaceMembershipRequest {
        /// An active Workspace Manager adds a person (2FA within 900 s).
        AddMember {
            operation_id: RequestId,
            workspace_id: WorkspaceId,
            target_person_id: PersonId,
            role: WorkspaceRole,
        },
        /// An active Workspace Manager changes a member's role (2FA within 900 s).
        UpdateMemberRole {
            operation_id: RequestId,
            workspace_id: WorkspaceId,
            target_person_id: PersonId,
            role: WorkspaceRole,
        },
        /// An active Workspace Manager removes a member (2FA within 900 s).
        RemoveMember {
            operation_id: RequestId,
            workspace_id: WorkspaceId,
            target_person_id: PersonId,
        },
        /// The caller leaves the workspace (no 2FA).
        LeaveWorkspace {
            operation_id: RequestId,
            workspace_id: WorkspaceId,
        },
        /// An Org Owner joins as Workspace Manager (`JoinAnyWorkspace`, 2FA within 900 s).
        JoinWorkspaceAsOwner {
            operation_id: RequestId,
            workspace_id: WorkspaceId,
        },
        /// An active member lists members in `membershipId` order.
        ListMembers {
            workspace_id: WorkspaceId,
            after: Option<MembershipCursor> => "Option::deserialize",
            limit: PersonWorkspacePageLimit,
        },
    }
}

person_wire_record! {
    /// One person's membership in one workspace. Central's internal
    /// incarnation counter for the row never crosses the wire.
    pub struct WorkspaceMemberRecord {
        pub membership_id: MembershipId,
        pub workspace_id: WorkspaceId,
        pub person_id: PersonId,
        pub role: WorkspaceRole,
        pub state: MembershipState,
        pub added_via: MembershipAddedVia,
        pub added_by_person_id: PersonId,
        pub created_at: Timestamp,
        pub updated_at: Timestamp,
    }
}

person_wire_record! {
    /// Where a `ListMembers` walk continues. Its workspace must be the listed
    /// workspace, or the call is refused `invalidCursor`.
    pub struct MembershipCursor {
        pub workspace_id: WorkspaceId,
        pub membership_id: MembershipId,
    }
}

person_wire_union! {
    tag = "result";
    /// The answer to one `WorkspaceMembershipRequest`.
    pub enum WorkspaceMembershipReply {
        /// `AddMember`, `UpdateMemberRole` and `JoinWorkspaceAsOwner`.
        Member { membership: WorkspaceMemberRecord },
        /// `RemoveMember`.
        Removed {
            workspace_id: WorkspaceId,
            person_id: PersonId,
        },
        /// `LeaveWorkspace`, including the caller-bound lost-reply retry.
        Left {
            workspace_id: WorkspaceId,
            person_id: PersonId,
        },
        /// `ListMembers`.
        MembersPage {
            members: Vec<WorkspaceMemberRecord>,
            next: Option<MembershipCursor> => "Option::deserialize",
        },
        Refused { reason: WorkspaceMembershipRefusal },
    }
}

person_wire_union! {
    tag = "kind";
    /// Why Central refused a membership call. `notMember` answers an unknown
    /// workspace and an unjoined one alike; only `joinWorkspaceAsOwner` can see
    /// `workspaceNotFound`.
    pub enum WorkspaceMembershipRefusal {
        NotPermitted {},
        SecondFactorRequired { within_seconds: NonZeroU32 },
        WorkspaceNotFound {},
        WorkspaceArchived {},
        NotMember {},
        NotWorkspaceManager {},
        LastWorkspaceManager {},
        TargetPersonInactive {},
        TargetNotMember {},
        AlreadyMember {},
        InvalidCursor {},
        OperationConflict {},
    }
}

#[cfg(test)]
#[path = "workspace_membership_test.rs"]
mod tests;
