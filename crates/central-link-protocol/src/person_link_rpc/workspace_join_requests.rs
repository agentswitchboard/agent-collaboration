//! Person Ask-to-Join calls (`data-and-access-spec` DA-R3): a discoverer asks to
//! join a workspace, and its Workspace Managers decide. Requests are
//! `workspace_join` rows in Central's shared durable action approval envelope
//! (`initiative/D119`), never live agent approvals.

use super::PersonWorkspacePageLimit;
use super::person_wire_codec::{person_wire_record, person_wire_union};
use super::workspace_membership::WorkspaceMemberRecord;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{IndependentReplyRpc, Rpc};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use workspace_ids::{JoinRequestId, PersonId, RequestId, WorkspaceId};
use workspace_model::Timestamp;
use workspace_model::workspace_membership::{
    JoinNote, JoinRequestOutcomeError, JoinRequestResolution, JoinRequestState, WorkspaceRole,
};

/// The Person link call that carries [`WorkspaceJoinRequestOp`].
pub struct WorkspaceJoinRequestRpc;

impl IndependentReplyRpc for WorkspaceJoinRequestRpc {}

impl Rpc for WorkspaceJoinRequestRpc {
    type Target = OrganizationId;
    type Request = WorkspaceJoinRequestOp;
    type Reply = Box<WorkspaceJoinRequestReply>;
}

/// A Workspace Manager's answer to a pending request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum JoinRequestDecision {
    Approve,
    Decline,
}

person_wire_union! {
    tag = "operation";
    /// One Ask-to-Join call.
    pub enum WorkspaceJoinRequestOp {
        /// A `DiscoverWorkspaces` holder asks to join an active workspace.
        RequestJoin {
            operation_id: RequestId,
            workspace_id: WorkspaceId,
            requested_role: WorkspaceRole,
            note: Option<JoinNote> => "Option::deserialize",
        },
        /// The requester withdraws their own pending request.
        WithdrawJoinRequest {
            operation_id: RequestId,
            join_request_id: JoinRequestId,
        },
        /// The caller's own requests, in `joinRequestId` order.
        ListMyJoinRequests {
            after: Option<MyJoinRequestCursor> => "Option::deserialize",
            limit: PersonWorkspacePageLimit,
        },
        /// An active Workspace Manager lists the workspace's requests.
        ListWorkspaceJoinRequests {
            workspace_id: WorkspaceId,
            after: Option<WorkspaceJoinRequestCursor> => "Option::deserialize",
            limit: PersonWorkspacePageLimit,
        },
        /// An active Workspace Manager decides a pending request (2FA within 900 s).
        DecideJoinRequest {
            operation_id: RequestId,
            workspace_id: WorkspaceId,
            join_request_id: JoinRequestId,
            decision: JoinRequestDecision,
        },
    }
}

person_wire_record! {
    check = MyJoinRequestRecord::check_outcome;
    /// The requester's view of their own request. It never names the deciding
    /// manager, so an unjoined requester learns nothing of the roster.
    pub struct MyJoinRequestRecord {
        pub join_request_id: JoinRequestId,
        pub workspace_id: WorkspaceId,
        pub requested_role: WorkspaceRole,
        pub note: Option<JoinNote> => "Option::deserialize",
        pub state: JoinRequestState,
        pub resolution_reason: Option<JoinRequestResolution> => "Option::deserialize",
        pub expires_at: Timestamp,
        pub created_at: Timestamp,
        pub updated_at: Timestamp,
    }
}

person_wire_record! {
    check = WorkspaceJoinRequestRecord::check_outcome;
    /// An active Workspace Manager's view of one request, with its decider.
    pub struct WorkspaceJoinRequestRecord {
        pub join_request_id: JoinRequestId,
        pub workspace_id: WorkspaceId,
        pub requester_person_id: PersonId,
        pub requested_role: WorkspaceRole,
        pub note: Option<JoinNote> => "Option::deserialize",
        pub state: JoinRequestState,
        pub resolution_reason: Option<JoinRequestResolution> => "Option::deserialize",
        pub decided_by_person_id: Option<PersonId> => "Option::deserialize",
        pub decided_at: Option<Timestamp> => "Option::deserialize",
        pub expires_at: Timestamp,
        pub created_at: Timestamp,
        pub updated_at: Timestamp,
    }
}

impl MyJoinRequestRecord {
    /// The state and its resolution agree (DA-R3). Decoding refuses a record
    /// that fails this.
    pub fn check_outcome(&self) -> Result<(), JoinRequestOutcomeError> {
        self.state.check_resolution(self.resolution_reason)
    }
}

impl WorkspaceJoinRequestRecord {
    /// The state, its resolution, its decider and its decision time agree
    /// (DA-R3). Decoding refuses a record that fails this.
    pub fn check_outcome(&self) -> Result<(), JoinRequestOutcomeError> {
        self.state.check_resolution(self.resolution_reason)?;
        self.state.check_decision(
            self.decided_by_person_id.is_some(),
            self.decided_at.is_some(),
        )
    }
}

person_wire_record! {
    /// Where a `ListMyJoinRequests` walk continues; it must name the caller.
    pub struct MyJoinRequestCursor {
        pub requester_person_id: PersonId,
        pub join_request_id: JoinRequestId,
    }
}

person_wire_record! {
    /// Where a `ListWorkspaceJoinRequests` walk continues; it must name the
    /// listed workspace.
    pub struct WorkspaceJoinRequestCursor {
        pub workspace_id: WorkspaceId,
        pub join_request_id: JoinRequestId,
    }
}

person_wire_union! {
    tag = "result";
    /// The answer to one `WorkspaceJoinRequestOp`. A retry within 24 hours
    /// answers with the original receipt; live lists show the current state.
    pub enum WorkspaceJoinRequestReply {
        Requested { request: MyJoinRequestRecord },
        Withdrawn { join_request_id: JoinRequestId },
        /// Includes a request declined because the requester's standing
        /// changed, with no membership.
        Decided {
            request: WorkspaceJoinRequestRecord,
            membership: Option<WorkspaceMemberRecord> => "Option::deserialize",
        },
        MyRequestsPage {
            requests: Vec<MyJoinRequestRecord>,
            next: Option<MyJoinRequestCursor> => "Option::deserialize",
        },
        WorkspaceRequestsPage {
            requests: Vec<WorkspaceJoinRequestRecord>,
            next: Option<WorkspaceJoinRequestCursor> => "Option::deserialize",
        },
        Refused { reason: WorkspaceJoinRequestRefusal },
    }
}

person_wire_union! {
    tag = "kind";
    /// Why Central refused an Ask-to-Join call.
    pub enum WorkspaceJoinRequestRefusal {
        NotPermitted {},
        SecondFactorRequired { within_seconds: NonZeroU32 },
        NotMember {},
        NotWorkspaceManager {},
        WorkspaceNotFound {},
        WorkspaceArchived {},
        AlreadyMember {},
        PendingRequestExists {},
        JoinRequestNotFound {},
        JoinRequestAlreadyTerminal {},
        InvalidCursor {},
        OperationConflict {},
    }
}

#[cfg(test)]
#[path = "workspace_join_requests_test.rs"]
mod tests;
