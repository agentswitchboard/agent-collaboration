#![deny(clippy::wildcard_enum_match_arm)]
use super::{Accounts, HarnessAccountCommandError as Error};

use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    HarnessAuthMethod, PersonId, PrincipalSlotId, ProfileAdminStatus, ProfileLabel,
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
        owner_person_id: PersonId,
        auth_method: HarnessAuthMethod,
    ) -> Result<AccountProfile, Error> {
        let now = self.clock.utc_now().timestamp_millis();
        let profile = AccountProfile {
            profile_id: AccountProfileId::new_v7(now.unsigned_abs(), entropy()?),
            label: ProfileLabel::try_from(label)?,
            harness: AccountHarnessKind::Codex,
            owner_person_id,
            auth_method,
            local_principal_digest: None,
            admin_status: ProfileAdminStatus::Enabled,
            principal_slot_id: Some(PrincipalSlotId::new_v7(now.unsigned_abs(), entropy()?)),
            credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.sync_profile(&profile).await?;
        self.store.save_profile(&profile).await?;
        self.profile(profile.profile_id).await
    }
}
