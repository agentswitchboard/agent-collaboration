//! Central observations carry closed classifications and bounded, log-safe row IDs.
use fleet_runtime_ports::SkippedStoredRows;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoredList {
    PersonSessions,
    EndedSessionsSince,
    RegisteredSessions,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CentralObservation {
    UnreadableStoredRows {
        list: StoredList,
        skipped: SkippedStoredRows,
    },
    MacCallLedgerSaturated {
        capacity: usize,
    },
    EngineAlarmNotPublished {
        failure: central_storage::StoreFailure,
    },
    EngineStoreDown {
        kind: central_engine_model::MachineKind,
        key: central_engine_model::InstanceKey,
        failure: central_storage::StoreFailure,
    },
    EngineItemFailed {
        kind: central_engine_model::MachineKind,
        key: central_engine_model::InstanceKey,
        failure: central_engine_model::ItemFailureClass,
        count: u32,
        retired: bool,
        /// The workspaces a notice unit failure affected; empty for machine subjects.
        workspaces: Vec<workspace_model::WorkspaceId>,
    },
    /// A closed refusal classification; never statement bytes, key ids or tokens.
    OrganizationStatementRefused {
        organization: fleet_identity_protocol::OrganizationId,
        refusal: crate::FleetOrganizationStatementRefusal,
    },
}
