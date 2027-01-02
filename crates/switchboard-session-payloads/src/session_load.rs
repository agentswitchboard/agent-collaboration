//! A caller's admitted load of a saved session, and what the Router reports about it.

use workspace_ids::{SessionOperationId, SessionReadAddress};

use crate::object_reader::{wire_object, wire_string_enum};

wire_object! {
    /// The caller's request to start a session load under an operation ID it already holds.
    pub struct LoadRequest {
        #[serde(default, skip_serializing_if="Option::is_none")]
        pub side_lease_id: Option<workspace_ids::SideLeaseId>,
        pub address: SessionReadAddress,
        pub operation_id: SessionOperationId,
    }
}

wire_object! {
    /// The caller's read-only query for a load identified by its address and operation ID.
    pub struct LoadQuery {
        #[serde(default, skip_serializing_if="Option::is_none")]
        pub side_lease_id: Option<workspace_ids::SideLeaseId>,
        pub address: SessionReadAddress,
        pub operation_id: SessionOperationId,
    }
}

wire_object! {
    /// The answer body for a load request or load query: the caller's operation and its state.
    /// A load that cannot run ends with a read ending instead of a body.
    pub struct LoadBody {
        pub operation_id: SessionOperationId,
        pub state: LoadState,
    }
}

wire_string_enum! {
    /// Where one admitted load stands: `loading` while the agent program starts, then `loaded`
    /// once the session can be followed live.
    pub enum LoadState {
        Loading,
        Loaded,
    }
}
