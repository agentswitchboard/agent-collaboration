#![deny(clippy::wildcard_enum_match_arm)]
use super::{
    Accounts, HarnessAccountCommandError as Error, Output,
    parse::{Management, ProfileIdentity},
};

use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    HarnessAuthMethod, PrincipalSlotId, ProfileAdminStatus, ProfileLabel,
};

pub(super) fn entropy() -> Result<[u8; 10], Error> {
    let mut bytes = [0; 10];
    getrandom::fill(&mut bytes).map_err(|_| Error::Entropy)?;
    Ok(bytes)
}

impl Accounts {
    pub(super) async fn harness_profile(
        &self,
        harness: AccountHarnessKind,
        id: AccountProfileId,
    ) -> Result<AccountProfile, Error> {
        self.store
            .load_profile(id)
            .await?
            .filter(|p| p.harness == harness)
            .ok_or(Error::UnknownProfile)
    }

    pub(super) async fn manage(
        &self,
        harness: AccountHarnessKind,
        action: Management,
        json: bool,
    ) -> Result<Output, Error> {
        let (id, status) = match action {
            Management::List | Management::Status { profile: None } => {
                if !json && matches!(action, Management::List) {
                    let inventory = self.store.account_inventory(Some(harness)).await?;
                    return Ok(Output::List {
                        rows: inventory.profiles,
                        organization_accounts: self
                            .store
                            .count_organization_accounts(Some(harness))
                            .await?,
                        unreadable: inventory.unreadable_ids.len(),
                    });
                }
                return Ok(Output::List {
                    rows: self.store.list_profiles(harness).await?,
                    organization_accounts: 0,
                    unreadable: 0,
                });
            }
            Management::Status { profile: Some(id) } => {
                return Ok(Output::Profile(self.harness_profile(harness, id).await?));
            }
            Management::Disable { profile } => (profile, ProfileAdminStatus::Disabled),
            Management::Enable { profile } => (profile, ProfileAdminStatus::Enabled),
            Management::Drain { profile } => (profile, ProfileAdminStatus::Draining),
            Management::Retire { profile } => (profile, ProfileAdminStatus::Retired),
        };
        self.harness_profile(harness, id).await?;
        self.store
            .set_admin_status(id, status, self.clock.utc_now().timestamp_millis())
            .await?;
        Ok(Output::Profile(self.harness_profile(harness, id).await?))
    }

    pub(super) async fn add(
        &self,
        harness: AccountHarnessKind,
        identity: ProfileIdentity,
        auth_method: HarnessAuthMethod,
    ) -> Result<AccountProfile, Error> {
        let now = self.clock.utc_now().timestamp_millis();
        let profile = AccountProfile {
            profile_id: AccountProfileId::new_v7(now.unsigned_abs(), entropy()?),
            label: ProfileLabel::try_from(identity.label)?,
            harness,
            owner_person_id: identity.owner_person_id,
            auth_method,
            local_principal_digest: None,
            admin_status: ProfileAdminStatus::Enabled,
            principal_slot_id: Some(PrincipalSlotId::new_v7(now.unsigned_abs(), entropy()?)),
            credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        codex_router_host::HarnessDefaultHomes::beside_codex_home(&self.default_home)?
            .prepare_profile_home(
                std::path::absolute(&self.root)?,
                &profile,
                self.clock.clone(),
            )
            .await?;
        self.store.save_profile(&profile).await?;
        self.harness_profile(harness, profile.profile_id).await
    }
}
