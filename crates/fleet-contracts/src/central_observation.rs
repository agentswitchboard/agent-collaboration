//! Central observations carry closed classifications, never request data,
//! assertions or identities.

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CentralObservation {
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
    /// Totals for one committed workspace page, without recipient identities.
    WorkspaceNoticeSkips {
        workspace: workspace_model::WorkspaceId,
        unresolved: usize,
        unreadable: usize,
        expired: usize,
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
