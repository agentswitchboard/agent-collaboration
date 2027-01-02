//! Atomic registration and reauthentication on the account store's existing pool.
use super::AsyncSqliteStateStore;
use crate::antigravity_accounts::{
    AccountAuthState, AntigravityAccount, AntigravityAccountId, AntigravityAccountLabel,
    AntigravityProfileHome, AuthFence, EnrolledPrincipal, ReauthResult, RegistryError,
    parse_identity,
};
use chrono::{DateTime, Utc};
use std::path::Path;
use uuid::Uuid;
type Result<T> = std::result::Result<T, RegistryError>;
impl AsyncSqliteStateStore {
    pub async fn register_antigravity_account(
        &self,
        id: AntigravityAccountId,
        label: &AntigravityAccountLabel,
        profile: &AntigravityProfileHome,
        principal: &EnrolledPrincipal,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let account = id.uuid().to_string();
        AntigravityProfileHome::parse(profile.path())?;
        let path = profile
            .path()
            .to_str()
            .ok_or(RegistryError::Invalid("profile_home"))?;
        let stamp = now.timestamp_millis();
        if stamp < 0 {
            return Err(RegistryError::Invalid("created_at"));
        }
        sqlx::query!("INSERT INTO antigravity_accounts
            (account_id,label,profile_home,principal_key,principal_redacted,auth_state,auth_revision,created_at,updated_at)
            VALUES (?,?,?,?,?,'valid',0,?,?)",
            account, label.as_str(), path, principal.digest(), principal.redacted(), stamp, stamp,
        )
            .execute(&self.pool).await?;
        Ok(())
    }

    pub async fn antigravity_accounts(&self) -> Result<Vec<AntigravityAccount>> {
        let rows = sqlx::query!("SELECT account_id,label,profile_home,principal_key,principal_redacted,
             auth_state,auth_revision,reauth_attempt_id,created_at,updated_at FROM antigravity_accounts ORDER BY label")
            .fetch_all(&self.pool).await?;
        rows.into_iter()
            .map(|row| {
                let principal =
                    EnrolledPrincipal::from_stored(row.principal_key, row.principal_redacted)?;
                if row.created_at < 0 || row.updated_at < row.created_at {
                    return Err(RegistryError::Invalid("timestamps"));
                }
                Ok(AntigravityAccount {
                    account_id: AntigravityAccountId::parse(&row.account_id)?,
                    label: AntigravityAccountLabel::parse(&row.label)?,
                    profile_home: AntigravityProfileHome::from_stored(Path::new(
                        &row.profile_home,
                    ))?,
                    principal,
                    fence: AuthFence::decode(
                        &row.auth_state,
                        row.auth_revision,
                        row.reauth_attempt_id.as_deref(),
                    )?,
                    created_at: DateTime::from_timestamp_millis(row.created_at)
                        .ok_or(RegistryError::Invalid("created_at"))?,
                    updated_at: DateTime::from_timestamp_millis(row.updated_at)
                        .ok_or(RegistryError::Invalid("updated_at"))?,
                })
            })
            .collect()
    }

    pub async fn read_auth_fence(&self, id: AntigravityAccountId) -> Result<AuthFence> {
        let account = id.uuid().to_string();
        let row = sqlx::query!(
            "SELECT auth_state,auth_revision,reauth_attempt_id FROM antigravity_accounts WHERE account_id=?",
            account,
        )
            .fetch_optional(&self.pool).await?.ok_or(RegistryError::Missing)?;
        AuthFence::decode(
            &row.auth_state,
            row.auth_revision,
            row.reauth_attempt_id.as_deref(),
        )
    }

    /// Recovery is permitted only while the caller owns the exclusive profile lock.
    pub async fn begin_reauth(
        &self,
        id: AntigravityAccountId,
        attempt: Uuid,
        recover_abandoned: bool,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let account = id.uuid().to_string();
        let token = attempt.to_string();
        parse_identity(&token)?;
        let current = self.read_auth_fence(id).await?;
        if let AccountAuthState::Reauthenticating(old) = current.state
            && (!recover_abandoned || old == attempt)
        {
            return Err(RegistryError::Conflict);
        }
        let stamp = now.timestamp_millis();
        let changed = sqlx::query!(
            "UPDATE antigravity_accounts SET auth_state='reauthenticating',
            auth_revision=auth_revision+1,reauth_attempt_id=?,updated_at=MAX(updated_at,?)
            WHERE account_id=? AND auth_revision=? AND auth_revision<9223372036854775806",
            token,
            stamp,
            account,
            current.revision
        )
        .execute(&self.pool)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(RegistryError::Conflict);
        }
        Ok(())
    }

    pub async fn finish_reauth(
        &self,
        id: AntigravityAccountId,
        attempt: Uuid,
        next: ReauthResult,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let account = id.uuid().to_string();
        let token = attempt.to_string();
        parse_identity(&token)?;
        let stamp = now.timestamp_millis();
        let changed = sqlx::query!(
            "UPDATE antigravity_accounts SET auth_state=?,auth_revision=auth_revision+1,
            reauth_attempt_id=NULL,updated_at=MAX(updated_at,?) WHERE account_id=? AND auth_state='reauthenticating'
            AND reauth_attempt_id=? AND auth_revision>=0 AND auth_revision<9223372036854775807",
            next.tag(), stamp, account, token,
        ).execute(&self.pool).await?;
        if changed.rows_affected() != 1 {
            return Err(RegistryError::Conflict);
        }
        Ok(())
    }
}
