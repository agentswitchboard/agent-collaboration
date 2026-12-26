use crate::{
    AccountStore,
    rows::{ProfileRow, admin_tag, auth_method_tag, changed, credit_policy_tag, harness_tag},
};
use Error::Unavailable;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    AdapterPortError as Error, CreditUsagePolicy, LocalPrincipalDigest, ObservationId,
    ProfileAdminStatus, QuotaRunRateObservation as Observation, WeeklyQuotaFloorBps,
};

impl AccountStore {
    /// Cleanup must preserve even organization-owned and unreadable profiles.
    pub async fn contains_profile_row(&self, id: AccountProfileId) -> Result<bool, Error> {
        let key = String::from(id);
        Ok(
            sqlx::query_scalar!("SELECT id FROM account_profiles WHERE id=?", key)
                .fetch_optional(&self.readers)
                .await
                .map_err(|_| Unavailable)?
                .is_some(),
        )
    }

    /// Inspect both types of record once for a text list or the startup log.
    pub async fn account_inventory(
        &self,
        harness: Option<AccountHarnessKind>,
    ) -> Result<crate::AccountInventory, Error> {
        let mut unreadable_ids = Vec::new();
        let profiles = self.read_profiles(harness, &mut unreadable_ids).await?;
        self.read_projections(harness, &mut unreadable_ids).await?;
        Ok(crate::AccountInventory {
            profiles,
            unreadable_ids,
        })
    }

    // Keep the harness predicate indexable. Startup also needs records whose
    // harness tag itself is damaged, so it reads the full local inventory.
    async fn read_profiles(
        &self,
        harness: Option<AccountHarnessKind>,
        unreadable_ids: &mut Vec<String>,
    ) -> Result<Vec<AccountProfile>, Error> {
        let rows: Vec<ProfileRow> = match harness {
            Some(harness) => {
                let kind = harness_tag(harness);
                sqlx::query_as!(ProfileRow, r#"SELECT id, harness, label, owner_person_id AS "owner_person_id!", auth_method,
                    admin_status, weekly_quota_floor_bps, credit_usage_policy,
                    principal_slot_id, local_principal_digest, created_at, updated_at
             FROM account_profiles WHERE harness=? AND owner_person_id IS NOT NULL ORDER BY id"#, kind)
                .fetch_all(&self.readers).await
            }
            // Once at the Router's start, over this person's own rows; a limit would hide some (D204).
            None => sqlx::query_as!(ProfileRow, r#"SELECT id, harness, label, owner_person_id AS "owner_person_id!", auth_method,
                    admin_status, weekly_quota_floor_bps, credit_usage_policy,
                    principal_slot_id, local_principal_digest, created_at, updated_at
             FROM account_profiles WHERE owner_person_id IS NOT NULL"#)
                .fetch_all(&self.readers).await,
        }.map_err(|_| Unavailable)?;
        Ok(crate::rows::readable_rows(
            rows,
            |row| &row.id,
            unreadable_ids,
        ))
    }

    /// The Host reports the machine total. A CLI list counts just its harness.
    pub async fn count_organization_accounts(
        &self,
        harness: Option<AccountHarnessKind>,
    ) -> Result<u64, Error> {
        let count = match harness {
            Some(harness) => {
                let kind = harness_tag(harness);
                sqlx::query_scalar!(
                    r#"SELECT COUNT(*) AS "count!: i64" FROM account_profiles
                       WHERE harness=? AND owner_person_id IS NULL"#,
                    kind
                )
                .fetch_one(&self.readers)
                .await
            }
            // Once at the Router's start, over this person's own rows; a limit would hide some (D204).
            None => sqlx::query_scalar!(
                r#"SELECT COUNT(*) AS "count!: i64" FROM account_profiles WHERE owner_person_id IS NULL"#
            )
            .fetch_one(&self.readers)
            .await,
        }
        .map_err(|_| Unavailable)?;
        u64::try_from(count).map_err(|_| Unavailable)
    }

    pub async fn set_principal_digest_and_slot(
        &self,
        id: AccountProfileId,
        digest: &LocalPrincipalDigest,
        slot: switchboard_account_contracts::PrincipalSlotId,
        updated_at_ms: i64,
    ) -> Result<(), Error> {
        let key = String::from(id);
        let value = digest.as_storage_str();
        let principal = String::from(slot);
        let result = sqlx::query!(
            "UPDATE account_profiles
             SET local_principal_digest=?, principal_slot_id=?, updated_at=?
             WHERE id=? AND owner_person_id IS NOT NULL AND updated_at<=?
               AND (local_principal_digest IS NULL OR local_principal_digest=?)
               AND (principal_slot_id IS NULL OR principal_slot_id=?)",
            value,
            principal,
            updated_at_ms,
            key,
            updated_at_ms,
            value,
            principal
        )
        .execute(&mut *self.connection.lock().await)
        .await;
        changed(result)
    }
    pub async fn set_profile_policy(
        &self,
        id: AccountProfileId,
        policy: Option<CreditUsagePolicy>,
        floor: Option<Option<WeeklyQuotaFloorBps>>,
        updated_at_ms: i64,
    ) -> Result<(), Error> {
        let key = String::from(id);
        let policy = policy.map(credit_policy_tag);
        let set_floor = floor.is_some();
        let value = floor.flatten().map(|f| i64::from(f.as_bps()));
        let result = sqlx::query!(
            "UPDATE account_profiles
             SET credit_usage_policy=COALESCE(?,credit_usage_policy),
                 weekly_quota_floor_bps=CASE WHEN ? THEN ? ELSE weekly_quota_floor_bps END,
                 updated_at=?
             WHERE id=? AND owner_person_id IS NOT NULL AND updated_at<=?",
            policy,
            set_floor,
            value,
            updated_at_ms,
            key,
            updated_at_ms
        )
        .execute(&mut *self.connection.lock().await)
        .await;
        changed(result)
    }
}
impl AccountProfileStorePort for AccountStore {
    async fn load_profile(&self, id: AccountProfileId) -> Result<Option<AccountProfile>, Error> {
        let key = String::from(id);
        sqlx::query_as!(
            ProfileRow,
            r#"SELECT id, harness, label, owner_person_id AS "owner_person_id!", auth_method,
                    admin_status, weekly_quota_floor_bps, credit_usage_policy,
                    principal_slot_id, local_principal_digest, created_at, updated_at
             FROM account_profiles WHERE id=? AND owner_person_id IS NOT NULL"#,
            key
        )
        .fetch_optional(&self.readers)
        .await
        .map_err(|_| Unavailable)?
        .map(TryInto::try_into)
        .transpose()
    }

    async fn list_profiles(
        &self,
        harness: AccountHarnessKind,
    ) -> Result<Vec<AccountProfile>, Error> {
        self.read_profiles(Some(harness), &mut Vec::new()).await
    }

    // A full save replaces policy too. Use the targeted setters for partial edits
    // so a stale profile with a newer timestamp cannot revert another edit.
    async fn save_profile(&self, profile: &AccountProfile) -> Result<(), Error> {
        if profile.created_at_ms < 0 || profile.updated_at_ms < profile.created_at_ms {
            return Err(Unavailable);
        }
        let key = String::from(profile.profile_id);
        let harness = harness_tag(profile.harness);
        let label = profile.label.as_str();
        let owner = profile.owner_person_id.as_str();
        let auth_method = auth_method_tag(profile.auth_method);
        let digest = profile
            .local_principal_digest
            .as_ref()
            .map(LocalPrincipalDigest::as_storage_str);
        let policy = credit_policy_tag(profile.credit_usage_policy);
        let admin = admin_tag(profile.admin_status);
        let floor = profile
            .weekly_quota_floor_bps
            .map(|value| i64::from(value.as_bps()));
        let principal = profile.principal_slot_id.map(String::from);
        changed(
            sqlx::query!(
                "INSERT INTO account_profiles
                    (id, harness, label, owner_person_id, auth_method,
                     admin_status, weekly_quota_floor_bps, credit_usage_policy,
                     principal_slot_id, local_principal_digest, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT(id) DO UPDATE SET
                    label=excluded.label, admin_status=excluded.admin_status,
                    credit_usage_policy=excluded.credit_usage_policy,
                    weekly_quota_floor_bps=excluded.weekly_quota_floor_bps,
                    principal_slot_id=excluded.principal_slot_id,
                    local_principal_digest=excluded.local_principal_digest,
                    updated_at=excluded.updated_at
                 WHERE harness=excluded.harness AND owner_person_id=excluded.owner_person_id
                   AND auth_method=excluded.auth_method
                   AND (local_principal_digest IS NULL OR local_principal_digest=excluded.local_principal_digest)
                   AND created_at=excluded.created_at AND updated_at<=excluded.updated_at",
                key,
                harness,
                label,
                owner,
                auth_method,
                admin,
                floor,
                policy,
                principal,
                digest,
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
                 WHERE id=? AND owner_person_id IS NOT NULL AND updated_at<=?",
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
                 WHERE id=? AND owner_person_id IS NOT NULL AND updated_at<=?",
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
                 WHERE id=? AND owner_person_id IS NOT NULL AND updated_at<=?",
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
        let obs = crate::run_rate::validate_observation(obs, now_ms, now_ms)?;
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
        )?;
        self.prune_after_insert(now_ms, obs.window_minutes).await;
        Ok(())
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

    async fn load_run_rate_span(
        &self,
        profile_id: AccountProfileId,
        window_minutes: u32,
        reset_at_ms: i64,
        now_ms: i64,
    ) -> Result<Option<switchboard_account_contracts::RunRateSpan>, Error> {
        self.read_span(profile_id, window_minutes, reset_at_ms, now_ms)
            .await
    }
}

#[cfg(test)]
#[path = "profiles_test.rs"]
mod tests;
