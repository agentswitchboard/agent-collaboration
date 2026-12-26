use Error::Unavailable;
use switchboard_account_contracts::{
    AccountProfileId, AdapterPortError as Error, ProjectionId, ProjectionReport, ProjectionState,
};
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

const STATES: [(ProjectionState, &str); 5] = [
    (ProjectionState::Unprojected, "unprojected"),
    (ProjectionState::Syncing, "syncing"),
    (ProjectionState::Projected, "projected"),
    (ProjectionState::DriftDetected, "drift_detected"),
    (ProjectionState::Failed, "failed"),
];

impl ProfileProjection {
    pub(super) fn validate(&self) -> Result<(), Error> {
        if self.updated_at_ms < 0
            || self.report.revision == 0
            || self.report.observed_digest.as_deref().is_some_and(|d| {
                d.len() != 128
                    || !d
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
            || (self.report.state == ProjectionState::Projected
                && self.report.observed_digest.is_none())
            || self.error_code.as_deref().is_some_and(|code| {
                !(1..=64).contains(&code.len())
                    || !code
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            })
        {
            return Err(Unavailable);
        }
        Ok(())
    }

    pub(super) fn state_tag(&self) -> Result<&'static str, Error> {
        STATES
            .iter()
            .find(|(s, _)| *s == self.report.state)
            .map(|(_, s)| *s)
            .ok_or(Unavailable)
    }
}

pub(super) struct ProjectionRow {
    pub(super) id: String,
    pub(super) profile_id: String,
    pub(super) workspace_id: String,
    pub(super) bundle_revision: i64,
    pub(super) state: String,
    pub(super) applied_digest: Option<String>,
    pub(super) error_code: Option<String>,
    pub(super) created_at: i64,
    pub(super) updated_at: i64,
}

impl TryFrom<ProjectionRow> for ProfileProjection {
    type Error = Error;

    fn try_from(r: ProjectionRow) -> Result<Self, Error> {
        if r.created_at < 0 || r.updated_at < r.created_at {
            return Err(Unavailable);
        }
        let state = STATES
            .iter()
            .find(|(_, s)| *s == r.state)
            .map(|(s, _)| *s)
            .ok_or(Unavailable)?;
        let row = ProfileProjection {
            id: r.id.try_into().map_err(|_| Unavailable)?,
            profile_id: r.profile_id.try_into().map_err(|_| Unavailable)?,
            workspace_id: r.workspace_id.parse().map_err(|_| Unavailable)?,
            report: ProjectionReport {
                state,
                revision: r.bundle_revision.try_into().map_err(|_| Unavailable)?,
                observed_digest: r.applied_digest,
            },
            error_code: r.error_code,
            updated_at_ms: r.updated_at,
        };
        row.validate()?;
        Ok(row)
    }
}
