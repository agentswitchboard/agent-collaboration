//! Inspect: what a reader may do with a session now. Inspecting never pins, loads or starts it.

use workspace_ids::{HistoryId, RouterRunId, SessionReadAddress};

use crate::object_reader::{wire_enum, wire_object};
use crate::position_number::IssuedPosition;
use crate::read_contract_version::ReadContractVersion;
use crate::read_endings::SessionCallResponse;

wire_object! {
    /// The caller's request to inspect one session.
    pub struct InspectRequest {
        #[serde(default, skip_serializing_if="Option::is_none")]
        pub side_lease_id: Option<workspace_ids::SideLeaseId>,
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
    }
}

wire_object! {
    /// What inspect found. The saved head is the last committed event when inspect read it;
    /// it is not a promise that the head is still the latest.
    pub struct InspectBody {
        pub readiness: SessionReadiness,
    }
}

wire_enum! {
    /// Whether the session is running or only saved.
    pub enum SessionReadiness {
        /// An agent program is running the session; its saved history and live run can be read.
        Live {
            history_id: HistoryId,
            saved_head: IssuedPosition,
            router_run_id: RouterRunId,
        },
        /// The session's history is saved and no agent program runs it. Reading never starts one;
        /// a load is its own admitted request.
        SavedNotLoaded {
            history_id: HistoryId,
            saved_head: IssuedPosition,
        },
    }
}

/// The reply to an inspect request.
pub type InspectResponse = SessionCallResponse<InspectBody>;
