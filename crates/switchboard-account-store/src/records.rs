use switchboard_account_contracts::{AccountProfileId, ProjectionId, ProjectionReport};
use workspace_ids::WorkspaceId;

/// A local listing can explain omissions without exposing database rows on the wire.
pub struct AccountInventory {
    pub profiles: Vec<switchboard_account_contracts::AccountProfile>,
    pub unreadable_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileProjection {
    pub id: ProjectionId,
    pub profile_id: AccountProfileId,
    pub workspace_id: WorkspaceId,
    pub report: ProjectionReport,
    pub error_code: Option<String>,
    pub updated_at_ms: i64,
}
