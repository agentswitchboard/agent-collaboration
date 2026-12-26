use crate::{
    AccountStore, ProfileProjection,
    records::ProjectionRow,
    rows::{changed, harness_tag},
};
use Error::Unavailable;
use switchboard_account_contracts::{AccountHarnessKind, AdapterPortError as Error};

impl AccountStore {
    pub async fn upsert_projection(&self, row: &ProfileProjection) -> Result<(), Error> {
        row.validate()?;
        let id = String::from(row.id);
        let profile = String::from(row.profile_id);
        let workspace = row.workspace_id.as_str();
        let revision = i64::try_from(row.report.revision).map_err(|_| Unavailable)?;
        let state = row.state_tag()?;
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
        let rows: Vec<ProjectionRow> = match harness {
            Some(harness) => {
                let kind = harness_tag(harness);
                sqlx::query_as!(ProjectionRow, "SELECT x.id, x.profile_id, x.workspace_id, x.bundle_revision, x.state,
                    x.applied_digest, x.error_code, x.created_at, x.updated_at
             FROM account_profiles p JOIN profile_extension_projections x ON x.profile_id=p.id
             WHERE p.harness=? AND p.owner_person_id IS NOT NULL ORDER BY x.profile_id, x.workspace_id", kind)
                    .fetch_all(&self.readers).await
            }
            // Once at the Router's start, over this person's own rows; a limit would hide some (D204).
            None => sqlx::query_as!(ProjectionRow, "SELECT x.id, x.profile_id, x.workspace_id, x.bundle_revision, x.state,
                    x.applied_digest, x.error_code, x.created_at, x.updated_at
             FROM account_profiles p JOIN profile_extension_projections x ON x.profile_id=p.id
             WHERE p.owner_person_id IS NOT NULL")
                .fetch_all(&self.readers).await,
        }.map_err(|_| Unavailable)?;
        Ok(crate::rows::readable_rows(
            rows,
            |row| &row.id,
            unreadable_ids,
        ))
    }
}
