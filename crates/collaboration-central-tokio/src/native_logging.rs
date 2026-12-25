//! Native logs retain closed classifications without request data.
use fleet_contracts::CentralObservation;
pub(crate) fn observe(observation: CentralObservation) {
    match observation {
        CentralObservation::UnreadableStoredRows { list, skipped } => {
            tracing::error!(target: "collaboration_central::storage", ?list, count = skipped.count(), skipped_ids = ?skipped.ids(), "unreadable stored rows");
        }
        CentralObservation::UnresolvedDisplayActors {
            organization,
            workspace,
            surface,
            reason,
            count,
        } => {
            tracing::warn!(target: "collaboration_central::workspace", organization=%organization.as_str(), ?workspace, ?surface, %reason, count, "unresolved display actors");
        }
        CentralObservation::MacCallLedgerSaturated { capacity } => {
            tracing::info!(target: "collaboration_central::link", capacity, "Mac call ledger saturated");
        }
        CentralObservation::EngineAlarmNotPublished { failure } => {
            tracing::warn!(target:"collaboration_central::engine",?failure,"central engine alarm not published")
        }
        CentralObservation::EngineStoreDown { kind, key, failure } => {
            tracing::warn!(target:"collaboration_central::engine",kind=kind.0,key=%key.0,?failure,"central engine store down")
        }
        CentralObservation::WorkspaceNoticeSkips {
            workspace,
            unresolved,
            unreadable,
            expired,
        } => {
            tracing::warn!(target: "collaboration_central::engine", %workspace, unresolved, unreadable, expired, "workspace notice skips");
        }
        CentralObservation::EngineItemFailed {
            kind,
            key,
            failure,
            count,
            retired,
            workspaces,
        } => {
            tracing::warn!(target:"collaboration_central::engine",kind=kind.0,key=%key.0,class=failure.storage_tag(),count,retired,?workspaces,"central engine item failed")
        }
        CentralObservation::OrganizationStatementRefused {
            organization,
            refusal,
        } => {
            tracing::info!(target:"collaboration_central::organization",organization=%organization.as_str(),?refusal,"organization statement refused")
        }
    }
}
