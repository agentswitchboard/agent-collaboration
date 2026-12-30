//! Waiting approvals: the approval waits a session's saved log had open at a pinned event N,
//! kept apart from the approval authority's own list. Reading never acts on an approval.

use switchboard_session_payloads::TurnId;
use workspace_ids::{ApprovalRequestId, HistoryId, PinId, SessionReadAddress};

use crate::object_reader::{wire_enum, wire_object};
use crate::position_number::IssuedPosition;
use crate::read_contract_version::ReadContractVersion;
use crate::read_endings::SessionCallResponse;

wire_object! {
    /// The caller's request for the waits open at an existing pin's event.
    pub struct WaitingApprovalsRequest {
        #[serde(default, skip_serializing_if="Option::is_none")]
        pub side_lease_id: Option<workspace_ids::SideLeaseId>,
        pub address: SessionReadAddress,
        pub pin_id: PinId,
        pub read_version: ReadContractVersion,
    }
}

wire_enum! {
    /// Which approval a wait was for, as far as this caller may see.
    pub enum ObservedWaitRequest {
        /// The caller is not a destination of this approval; only that a wait was open is shown.
        Redacted,
        /// The caller is a destination of this approval.
        Visible { approval_request_id: ApprovalRequestId },
    }
}

wire_object! {
    /// One approval wait the session's log had open at the pinned event.
    pub struct ObservedWait {
        /// The saved event that recorded the wait opening.
        pub opened_at: IssuedPosition,
        pub turn: Option<TurnId>,
        pub request: ObservedWaitRequest,
    }
}

wire_enum! {
    /// The approval authority's own list of what is waiting now, kept apart from the log.
    pub enum AuthorityWaitingList {
        /// The authority has not supplied a list. Never read as an empty list.
        Unavailable,
    }
}

wire_object! {
    /// What the log saw at the pinned event, beside the authority's current list.
    pub struct WaitingApprovalsBody {
        pub pin_id: PinId,
        pub history_id: HistoryId,
        pub as_of: IssuedPosition,
        pub observed: Vec<ObservedWait>,
        pub authority: AuthorityWaitingList,
    }
}

/// The reply to a waiting-approvals request.
pub type WaitingApprovalsResponse = SessionCallResponse<WaitingApprovalsBody>;
