use crate::{AccountStore, profiles::changed, rows::harness_tag};
use Error::Unavailable;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AdapterPortError as Error, ProjectionId,
    ProjectionReport, ProjectionState,
};
use workspace_ids::WorkspaceId;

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
    fn validate(&self) -> Result<(), Error> {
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
}

impl AccountStore {
    pub async fn upsert_projection(&self, row: &ProfileProjection) -> Result<(), Error> {
        row.validate()?;
        let id = String::from(row.id);
        let profile = String::from(row.profile_id);
        let workspace = row.workspace_id.as_str();
        let revision = i64::try_from(row.report.revision).map_err(|_| Unavailable)?;
        let state = STATES
            .iter()
            .find(|(s, _)| *s == row.report.state)
            .map(|(_, s)| *s)
            .ok_or(Unavailable)?;
        let digest = row.report.observed_digest.as_deref();
        let code = row.error_code.as_deref();
        let now = row.updated_at_ms;
        let result = sqlx::query!(
            "INSERT INTO profile_extension_projections
                (id, profile_id, workspace_id, bundle_revision, state,
                 applied_digest, error_code, created_at, updated_at)
             SELECT ?, id, ?, ?, ?, ?, ?, ?, ?
             FROM account_profiles WHERE id=? AND owner_person_id IS NOT NULL
             ON CONFLICT(profile_id, workspace_id) DO UPDATE SET
                bundle_revision=excluded.bundle_revision, state=excluded.state,
                applied_digest=excluded.applied_digest, error_code=excluded.error_code,
                updated_at=excluded.updated_at
             WHERE bundle_revision<=excluded.bundle_revision AND updated_at<=excluded.updated_at",
            id,
            workspace,
            revision,
            state,
            digest,
            code,
            now,
            now,
            profile
        )
        .execute(&mut *self.connection.lock().await)
        .await;
        changed(result)
    }

    pub async fn list_projections(
        &self,
        harness: AccountHarnessKind,
    ) -> Result<Vec<ProfileProjection>, Error> {
        self.read_projections(Some(harness), &mut Vec::new()).await
    }

    pub(super) async fn read_projections(
        &self,
        harness: Option<AccountHarnessKind>,
        unreadable_ids: &mut Vec<String>,
    ) -> Result<Vec<ProfileProjection>, Error> {
        let mut db = self.connection.lock().await;
        let rows: Vec<ProjectionRow> = match harness {
            Some(harness) => {
                let kind = harness_tag(harness);
                sqlx::query_as!(ProjectionRow, "SELECT x.id, x.profile_id, x.workspace_id, x.bundle_revision, x.state,
                    x.applied_digest, x.error_code, x.created_at, x.updated_at
             FROM account_profiles p JOIN profile_extension_projections x ON x.profile_id=p.id
             WHERE p.harness=? AND p.owner_person_id IS NOT NULL ORDER BY x.profile_id, x.workspace_id", kind)
                    .fetch_all(&mut *db).await
            }
            None => sqlx::query_as!(ProjectionRow, "SELECT x.id, x.profile_id, x.workspace_id, x.bundle_revision, x.state,
                    x.applied_digest, x.error_code, x.created_at, x.updated_at
             FROM account_profiles p JOIN profile_extension_projections x ON x.profile_id=p.id
             WHERE p.owner_person_id IS NOT NULL")
                .fetch_all(&mut *db).await,
        }.map_err(|_| Unavailable)?;
        drop(db);
        Ok(crate::rows::readable_rows(
            rows,
            |row| &row.id,
            unreadable_ids,
        ))
    }
}

struct ProjectionRow {
    id: String,
    profile_id: String,
    workspace_id: String,
    bundle_revision: i64,
    state: String,
    applied_digest: Option<String>,
    error_code: Option<String>,
    created_at: i64,
    updated_at: i64,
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
