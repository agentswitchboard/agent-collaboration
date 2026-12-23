#![deny(clippy::wildcard_enum_match_arm)]
use super::{Accounts, error};
use codex_account_adapter::{CodexAccountAdapter, CodexHomeManager, UnixSocketCodexConnector};
use std::{io::Write, time::Duration};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort, CeremonyId,
    CredentialClass, OnboardingChallenge, ProfileAdminStatus, ProfileHomeKind, ProfileLabel,
};

fn entropy() -> Result<[u8; 10], String> {
    let mut bytes = [0; 10];
    getrandom::fill(&mut bytes).map_err(error)?;
    Ok(bytes)
}

impl Accounts {
    pub(super) async fn add(
        &self,
        label: String,
        person: Option<String>,
        org: Option<String>,
        workspace: Option<String>,
    ) -> Result<AccountProfile, String> {
        let credential = match (person, org, workspace) {
            (Some(id), None, None) => CredentialClass::Personal {
                owner_person_id: id.parse().map_err(error)?,
            },
            (None, Some(organization_id), Some(id))
                if !organization_id.is_empty()
                    && organization_id.trim() == organization_id
                    && !organization_id.chars().any(char::is_control) =>
            {
                CredentialClass::OrgCommercial {
                    organization_id,
                    workspace_id: id.parse().map_err(error)?,
                }
            }
            _ => {
                return Err(error(
                    "supply a person or both an organization and a workspace",
                ));
            }
        };
        let now = self.clock.utc_now().timestamp_millis();
        let profile = AccountProfile {
            profile_id: AccountProfileId::new_v7(now.unsigned_abs(), entropy()?),
            label: ProfileLabel::try_from(label).map_err(error)?,
            harness: AccountHarnessKind::Codex,
            credential,
            home: ProfileHomeKind::ManagedIsolated,
            admin_status: ProfileAdminStatus::Enabled,
            principal_slot_id: None,
            weekly_quota_floor_bps: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        let homes = CodexHomeManager::for_router_root(&self.root, self.default_home.clone())
            .map_err(error)?;
        homes.prepare_profile_home(&profile).map_err(error)?;
        self.store.save_profile(&profile).await.map_err(error)?;
        self.profile(profile.profile_id).await
    }

    pub(super) async fn login(
        &self,
        id: AccountProfileId,
        confirm: bool,
        out: &mut (impl Write + Send),
        json: bool,
    ) -> Result<(), String> {
        let profile = self.profile(id).await?;
        if profile.home == ProfileHomeKind::DefaultHome {
            return Err(error("default home activation disabled"));
        }
        let homes = CodexHomeManager::for_router_root(&self.root, self.default_home.clone())
            .map_err(error)?;
        let connector = UnixSocketCodexConnector::new(self.clock.clone(), Duration::from_secs(15));
        let adapter = CodexAccountAdapter::new(
            homes,
            connector,
            self.clock.clone(),
            "codex".into(),
            false,
            Duration::from_secs(900),
        );
        let ceremony = CeremonyId::new_v7(
            self.clock.utc_now().timestamp_millis().unsigned_abs(),
            entropy()?,
        );
        let OnboardingChallenge::DeviceCode {
            verification_uri,
            user_code,
            expires_at_ms,
        } = adapter
            .begin_device_login(&profile, ceremony, confirm)
            .await
            .map_err(error)?
        else {
            return Err(error("expected device login"));
        };
        if json {
            writeln!(out,"{}",serde_json::json!({"verification_uri":verification_uri,"user_code":user_code.as_str(),"expires_at_ms":expires_at_ms}))
        }else{
            writeln!(out,"Visit {verification_uri} and enter {}",user_code.as_str())
        }.map_err(error)
    }
}
