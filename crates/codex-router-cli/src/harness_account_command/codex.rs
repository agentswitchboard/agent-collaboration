#![deny(clippy::wildcard_enum_match_arm)]
use super::{Accounts, HarnessAccountCommandError as Error};
use codex_account_adapter::CodexHomeManager;

use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort, CredentialClass,
    ProfileAdminStatus, ProfileHomeKind, ProfileLabel,
};

pub(super) fn entropy() -> Result<[u8; 10], Error> {
    let mut bytes = [0; 10];
    getrandom::fill(&mut bytes).map_err(|_| Error::Entropy)?;
    Ok(bytes)
}

impl Accounts {
    pub(super) async fn add(
        &self,
        label: String,
        person: Option<String>,
        org: Option<String>,
        workspace: Option<String>,
    ) -> Result<AccountProfile, Error> {
        let credential = match (person, org, workspace) {
            (Some(id), None, None) => CredentialClass::Personal {
                owner_person_id: id.parse().map_err(|_| Error::InvalidOwner)?,
            },
            (None, Some(organization_id), Some(id))
                if !organization_id.is_empty()
                    && organization_id.trim() == organization_id
                    && !organization_id.chars().any(char::is_control) =>
            {
                CredentialClass::OrgCommercial {
                    organization_id,
                    workspace_id: id.parse().map_err(|_| Error::InvalidOwner)?,
                }
            }
            _ => {
                return Err(Error::InvalidOwner);
            }
        };
        let now = self.clock.utc_now().timestamp_millis();
        let profile = AccountProfile {
            profile_id: AccountProfileId::new_v7(now.unsigned_abs(), entropy()?),
            label: ProfileLabel::try_from(label)?,
            harness: AccountHarnessKind::Codex,
            credential,
            home: ProfileHomeKind::ManagedIsolated,
            admin_status: ProfileAdminStatus::Enabled,
            principal_slot_id: None,
            credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        let homes = CodexHomeManager::for_router_root(&self.root, self.default_home.clone())?;
        homes.prepare_profile_home(&profile)?;
        self.store.save_profile(&profile).await?;
        self.profile(profile.profile_id).await
    }
}
