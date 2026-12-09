//! A signed-in person asks Central for a workspace-capability ticket to read sessions on one
//! machine (`sessions/DEL-23`, R58).
//!
//! The ticket grants exactly the workspaces where the person's live membership grants
//! `ReadSessions` and the machine's allowance is active, or the subset the request names. A
//! ticket holds at most 160 workspaces; asking for every readable workspace when there are more
//! is refused with [`IssueMachineCapabilityTicketRefusal::WorkspaceScopeTooWide`], never cut
//! short.

use super::person_wire_codec::{person_wire_record, person_wire_union};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{IndependentReplyRpc, Rpc};
use workspace_ids::{MachineId, TicketSigningKeyId, WorkspaceId};

/// Most workspaces one ticket grants (ticket v1, Track 1 §1.1).
pub const MAX_WORKSPACES_PER_TICKET: u16 = 160;

pub struct IssueMachineCapabilityTicketRpc;

impl IndependentReplyRpc for IssueMachineCapabilityTicketRpc {}

impl Rpc for IssueMachineCapabilityTicketRpc {
    type Target = OrganizationId;
    type Request = IssueMachineCapabilityTicket;
    type Reply = IssueMachineCapabilityTicketResult;
}

person_wire_record! {
    /// `workspace_ids` absent asks for every workspace the person may read on the machine.
    pub struct IssueMachineCapabilityTicket {
        pub machine_id: MachineId,
        pub workspace_ids: Option<Vec<WorkspaceId>> => "Option::deserialize",
    }
}

person_wire_record! {
    /// A ticket Central released after its guarded issuance committed.
    pub struct IssuedMachineCapabilityTicket {
        /// The canonical unpadded base64url ticket, at most 16,384 bytes.
        pub token: String,
        pub kid: TicketSigningKeyId,
        pub expires_at_ms: u64,
        /// The granted workspaces, ascending.
        pub workspace_ids: Vec<WorkspaceId>,
    }
}

person_wire_union! {
    tag = "kind";
    pub enum IssueMachineCapabilityTicketRefusal {
        /// The machine is unknown, revoked, or allowed into no workspace the person reads.
        NoReadableWorkspace {},
        /// A named workspace is not readable on the machine by this person now.
        WorkspaceNotReadable { workspace_id: WorkspaceId },
        /// More readable workspaces than one ticket holds; name a subset.
        WorkspaceScopeTooWide {
            readable_count: u32,
            max_per_ticket: u16,
        },
        /// The request names more than 160 workspaces, none, or one twice.
        InvalidWorkspaceSelection {},
        /// Central holds no usable signing key now, or the guarded release lost a race twice.
        IssuanceUnavailable {},
    }
}

person_wire_union! {
    tag = "result";
    pub enum IssueMachineCapabilityTicketResult {
        Issued { ticket: IssuedMachineCapabilityTicket },
        Refused { reason: IssueMachineCapabilityTicketRefusal },
    }
}
