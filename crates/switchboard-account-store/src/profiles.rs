use crate::{
    AccountStore,
    rows::{ProfileRow, admin_tag, credit_policy_tag, harness_tag, home_tag, valid_organization},
};
use Error::Unavailable;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    AdapterPortError as Error, CredentialClass, CreditUsagePolicy, ObservationId,
    ProfileAdminStatus, QuotaRunRateObservation as Observation, WeeklyQuotaFloorBps,
};

fn changed(result: Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error>) -> Result<(), Error> {
    match result {
        Ok(row) if row.rows_affected() == 1 => Ok(()),
        _ => Err(Unavailable),
    }
}
fn validate_observation(
    obs: Observation,
    created_at: i64,
    updated_at: i64,
) -> Result<Observation, Error> {
    if obs.remaining_bps > 10_000
        || obs.window_minutes == 0
        || obs.observed_at_ms < 0
        || obs.reset_at_ms <= obs.observed_at_ms
        || created_at < obs.observed_at_ms
        || updated_at < created_at
    {
        return Err(Unavailable);
    }
    Ok(obs)
}

impl AccountProfileStorePort for AccountStore {
    async fn load_profile(&self, id: AccountProfileId) -> Result<Option<AccountProfile>, Error> {
        let key = String::from(id);
        sqlx::query_as!(
            ProfileRow,
            "SELECT id, harness, label, home_kind, credential_class, owner_person_id,
                    organization_id, workspace_id, admin_status, weekly_quota_floor_bps, credit_usage_policy,
                    principal_slot_id, created_at, updated_at
             FROM account_profiles WHERE id=?",
            key
        )
        .fetch_optional(&mut *self.connection.lock().await)
        .await
        .map_err(|_| Unavailable)?
        .map(TryInto::try_into)
        .transpose()
    }

    // The (harness, label) index limits the search to this harness. SQLite uses
    // a temporary B-tree to order those matches by id instead of label.
    async fn list_profiles(
        &self,
        harness: AccountHarnessKind,
    ) -> Result<Vec<AccountProfile>, Error> {
        let kind = harness_tag(harness);
        sqlx::query_as!(
            ProfileRow,
            "SELECT id, harness, label, home_kind, credential_class, owner_person_id,
                    organization_id, workspace_id, admin_status, weekly_quota_floor_bps, credit_usage_policy,
                    principal_slot_id, created_at, updated_at
             FROM account_profiles WHERE harness=? ORDER BY id",
            kind
        )
        .fetch_all(&mut *self.connection.lock().await)
        .await
        .map_err(|_| Unavailable)?
        .into_iter()
        .map(TryInto::try_into)
        .collect()
    }

    // A full save replaces policy too. Use the targeted setters for partial edits
    // so a stale profile with a newer timestamp cannot revert another edit.
    async fn save_profile(&self, profile: &AccountProfile) -> Result<(), Error> {
        if profile.created_at_ms < 0 || profile.updated_at_ms < profile.created_at_ms {
            return Err(Unavailable);
        }
        let (class, owner, org, workspace) = match &profile.credential {
            CredentialClass::Personal { owner_person_id } => {
                ("personal", Some(owner_person_id.as_str()), None, None)
            }
            CredentialClass::OrgCommercial {
                organization_id,
                workspace_id,
            } => {
                if !valid_organization(organization_id) {
                    return Err(Unavailable);
                }
                (
                    "org_commercial",
                    None,
                    Some(organization_id.as_str()),
                    Some(workspace_id.as_str()),
                )
            }
        };
        let key = String::from(profile.profile_id);
        let harness = harness_tag(profile.harness);
        let label = profile.label.as_str();
        let home = home_tag(profile.home);
        let policy = credit_policy_tag(profile.credit_usage_policy);
        let admin = admin_tag(profile.admin_status);
        let floor = profile
            .weekly_quota_floor_bps
            .map(|value| i64::from(value.as_bps()));
        let principal = profile.principal_slot_id.map(String::from);
        changed(
            sqlx::query!(
                "INSERT INTO account_profiles
                    (id, harness, label, home_kind, credential_class, owner_person_id,
                     organization_id, workspace_id, admin_status, weekly_quota_floor_bps, credit_usage_policy,
                     principal_slot_id, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(id) DO UPDATE SET
                    label=excluded.label, admin_status=excluded.admin_status,
                    credit_usage_policy=excluded.credit_usage_policy,
                    weekly_quota_floor_bps=excluded.weekly_quota_floor_bps,
                    principal_slot_id=excluded.principal_slot_id, updated_at=excluded.updated_at
                 WHERE harness=excluded.harness AND credential_class=excluded.credential_class
                   AND owner_person_id IS excluded.owner_person_id
                   AND organization_id IS excluded.organization_id
                   AND workspace_id IS excluded.workspace_id AND home_kind=excluded.home_kind
                   AND created_at=excluded.created_at AND updated_at<=excluded.updated_at",
                key,
                harness,
                label,
                home,
                class,
                owner,
                org,
                workspace,
                admin,
                floor,
                policy,
                principal,
                profile.created_at_ms,
                profile.updated_at_ms
            )
            .execute(&mut *self.connection.lock().await)
            .await,
        )
    }

    async fn set_admin_status(
        &self,
        id: AccountProfileId,
        status: ProfileAdminStatus,
        updated_at_ms: i64,
    ) -> Result<(), Error> {
        let key = String::from(id);
        let value = admin_tag(status);
        changed(
            sqlx::query!(
                "UPDATE account_profiles SET admin_status=?, updated_at=?
                 WHERE id=? AND updated_at<=?",
                value,
                updated_at_ms,
                key,
                updated_at_ms
            )
            .execute(&mut *self.connection.lock().await)
            .await,
        )
    }

    async fn set_credit_usage_policy(
        &self,
        id: AccountProfileId,
        policy: CreditUsagePolicy,
        updated_at_ms: i64,
    ) -> Result<(), Error> {
        let key = String::from(id);
        let value = credit_policy_tag(policy);
        changed(
            sqlx::query!(
                "UPDATE account_profiles SET credit_usage_policy=?, updated_at=?
                 WHERE id=? AND updated_at<=?",
                value,
                updated_at_ms,
                key,
                updated_at_ms
            )
            .execute(&mut *self.connection.lock().await)
            .await,
        )
    }

    async fn set_weekly_floor(
        &self,
        id: AccountProfileId,
        floor: Option<WeeklyQuotaFloorBps>,
        updated_at_ms: i64,
    ) -> Result<(), Error> {
        let key = String::from(id);
        let value = floor.map(|f| i64::from(f.as_bps()));
        changed(
            sqlx::query!(
                "UPDATE account_profiles SET weekly_quota_floor_bps=?, updated_at=?
                 WHERE id=? AND updated_at<=?",
                value,
                updated_at_ms,
                key,
                updated_at_ms
            )
            .execute(&mut *self.connection.lock().await)
            .await,
        )
    }

    async fn record_run_rate_observation(
        &self,
        id: ObservationId,
        profile_id: AccountProfileId,
        obs: Observation,
        now_ms: i64,
    ) -> Result<(), Error> {
        let key = String::from(id);
        let profile = String::from(profile_id);
        let obs = validate_observation(obs, now_ms, now_ms)?;
        let minutes = i64::from(obs.window_minutes);
        let remaining = i64::from(obs.remaining_bps);
        changed(
            sqlx::query!(
                "INSERT INTO quota_run_rate_observations
                    (id, profile_id, window_minutes, reset_at_ms, remaining_bps,
                     observed_at_ms, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                key,
                profile,
                minutes,
                obs.reset_at_ms,
                remaining,
                obs.observed_at_ms,
                now_ms,
                now_ms
            )
            .execute(&mut *self.connection.lock().await)
            .await,
        )
    }

    async fn prune_run_rate_observations(
        &self,
        older_than_ms: i64,
        limit: u32,
    ) -> Result<u64, Error> {
        if older_than_ms < 0 || limit == 0 {
            return Err(Unavailable);
        }
        let result = sqlx::query!(
            "DELETE FROM quota_run_rate_observations
             WHERE id IN (
                 SELECT id FROM quota_run_rate_observations
                 WHERE observed_at_ms < ?
                 ORDER BY observed_at_ms ASC, id ASC
                 LIMIT ?
             )",
            older_than_ms,
            i64::from(limit)
        )
        .execute(&mut *self.connection.lock().await)
        .await
        .map_err(|_| Unavailable)?;
        Ok(result.rows_affected())
    }

    async fn load_run_rate_observations(
        &self,
        profile_id: AccountProfileId,
        since_ms: i64,
    ) -> Result<Vec<Observation>, Error> {
        let profile = String::from(profile_id);
        sqlx::query!(
            "SELECT id, window_minutes, reset_at_ms, remaining_bps,
                    observed_at_ms, created_at, updated_at
             FROM quota_run_rate_observations
             WHERE profile_id=? AND observed_at_ms>=?
             ORDER BY observed_at_ms, id",
            profile,
            since_ms
        )
        .fetch_all(&mut *self.connection.lock().await)
        .await
        .map_err(|_| Unavailable)?
        .into_iter()
        .map(|row| {
            ObservationId::try_from(row.id).map_err(|_| Unavailable)?;
            validate_observation(
                Observation {
                    observed_at_ms: row.observed_at_ms,
                    window_minutes: row.window_minutes.try_into().map_err(|_| Unavailable)?,
                    reset_at_ms: row.reset_at_ms,
                    remaining_bps: row.remaining_bps.try_into().map_err(|_| Unavailable)?,
                },
                row.created_at,
                row.updated_at,
            )
        })
        .collect()
    }
}

#[cfg(test)]
#[path = "profiles_test.rs"]
mod tests;
