use super::*;
use crate::test_fixtures::{manual_clock, personal, private_root};
use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
use switchboard_account_contracts::{
    AccountProfileId, AccountProfileStorePort, CreditUsagePolicy, ObservationId,
    ProfileAdminStatus, QuotaRunRateObservation, WeeklyQuotaFloorBps,
};
use switchboard_credential_custody::{CustodyAccountKey, MemorySecretCustodyBackend};
struct StoredProfile(Option<AccountProfile>);
impl AccountProfileStorePort for StoredProfile {
    async fn list_profiles(
        &self,
        _harness: AccountHarnessKind,
    ) -> Result<Vec<AccountProfile>, AdapterPortError> {
        panic!("unexpected store operation")
    }
    async fn set_admin_status(
        &self,
        _id: AccountProfileId,
        _status: ProfileAdminStatus,
        _updated_at_ms: i64,
    ) -> Result<(), AdapterPortError> {
        panic!("unexpected store operation")
    }
    async fn set_credit_usage_policy(
        &self,
        _id: AccountProfileId,
        _policy: CreditUsagePolicy,
        _updated_at_ms: i64,
    ) -> Result<(), AdapterPortError> {
        panic!("unexpected store operation")
    }
    async fn set_weekly_floor(
        &self,
        _id: AccountProfileId,
        _floor: Option<WeeklyQuotaFloorBps>,
        _updated_at_ms: i64,
    ) -> Result<(), AdapterPortError> {
        panic!("unexpected store operation")
    }
    async fn record_run_rate_observation(
        &self,
        _id: ObservationId,
        _profile_id: AccountProfileId,
        _obs: QuotaRunRateObservation,
        _now_ms: i64,
    ) -> Result<(), AdapterPortError> {
        panic!("unexpected store operation")
    }
    async fn prune_run_rate_observations(
        &self,
        _older_than_ms: i64,
        _limit: u32,
    ) -> Result<u64, AdapterPortError> {
        panic!("unexpected store operation")
    }
    async fn load_run_rate_span(
        &self,
        _profile_id: AccountProfileId,
        _window_minutes: u32,
        _reset_at_ms: i64,
        _now_ms: i64,
    ) -> Result<Option<switchboard_account_contracts::RunRateSpan>, AdapterPortError> {
        panic!("unexpected store operation")
    }
    async fn load_profile(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<AccountProfile>, AdapterPortError> {
        Ok(self.0.clone().filter(|p| p.profile_id == id))
    }
    async fn save_profile(&self, _profile: &AccountProfile) -> Result<(), AdapterPortError> {
        panic!("unexpected store operation")
    }
}

#[tokio::test]
async fn discard_refuses_saved_profiles_and_only_erases_after_successful_logout() {
    let (_tmp, root, default) = private_root();
    let homes = ClaudeHomeManager::for_router_root(&root, default).unwrap();
    let profile = personal(1, 1);
    let config = homes.prepare_profile_home(&profile).unwrap().config_dir;
    let marker = root.join("attempt");
    let executable = root.join("fixture");
    fs::write(
        &executable,
        format!(
            r#"#!/bin/sh
[ "$CLAUDE_CONFIG_DIR" = '{}' ] && [ -d "$CLAUDE_CONFIG_DIR" ] || exit 2
[ "$#" = 2 ] && [ "$1" = auth ] && [ "$2" = logout ] || exit 2
echo attempted > '{}'
[ ! -e "$CLAUDE_CONFIG_DIR/refuse" ] || exit 1
"#,
            config.display(),
            marker.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let clock = manual_clock();
    let cli =
        crate::NativeClaudeCli::new(executable, clock.clone(), Duration::from_secs(5), vec![]);
    let backend = Arc::new(MemorySecretCustodyBackend::default());
    let key = CustodyAccountKey::harness_token(profile.profile_id);
    backend.put_secret(&key, b"fixture").unwrap();
    let adapter = ClaudeAccountAdapter::new(
        homes,
        cli,
        backend.clone(),
        CustodyStoreId::generate(12).unwrap(),
        clock,
    );
    assert!(
        adapter
            .discard_new_profile(&profile, &StoredProfile(Some(profile.clone())))
            .await
            .is_err()
    );
    assert!(!marker.exists());
    fs::write(config.join("refuse"), "").unwrap();
    assert!(
        adapter
            .discard_new_profile(&profile, &StoredProfile(None))
            .await
            .is_err()
    );
    assert!(marker.exists() && config.exists() && backend.read_secret(&key).unwrap().is_some());
    fs::remove_file(config.join("refuse")).unwrap();
    fs::remove_file(&marker).unwrap();
    adapter
        .discard_new_profile(&profile, &StoredProfile(None))
        .await
        .unwrap();
    assert!(marker.exists());
    assert!(!config.parent().unwrap().exists());
    assert!(backend.read_secret(&key).unwrap().is_none());
}

#[tokio::test]
async fn interrupted_sealing_restores_a_readable_old_value_for_both_methods() {
    let (_tmp, root, default) = private_root();
    let homes = ClaudeHomeManager::for_router_root(&root, default).unwrap();
    let clock = manual_clock();
    let cli = crate::NativeClaudeCli::new(
        root.join("no-cli"),
        clock.clone(),
        Duration::from_secs(5),
        vec![],
    );
    let backend = Arc::new(MemorySecretCustodyBackend::default());
    let store = CustodyStoreId::generate(12).unwrap();
    let adapter = ClaudeAccountAdapter::new(homes, cli, backend.clone(), store, clock);
    for (seed, method, kind) in [
        (1, HarnessAuthMethod::ApiKey, API_KEY),
        (2, HarnessAuthMethod::SetupToken, SETUP_TOKEN),
    ] {
        let profile = AccountProfile {
            auth_method: method,
            ..personal(seed, 1)
        };
        let old = HarnessToken::copy_from("original").unwrap();
        let new = HarnessToken::copy_from("replacement").unwrap();
        adapter
            .sign_in_with_credential(&profile, &old)
            .await
            .unwrap()
            .commit();
        for explicit in [true, false] {
            let undo = adapter
                .sign_in_with_credential(&profile, &new)
                .await
                .unwrap();
            assert!(
                kind.load(backend.as_ref(), store, profile.profile_id)
                    .unwrap()
                    .expose_secret()
                    == "replacement"
            );
            if explicit {
                undo.restore().unwrap();
            } else {
                drop(undo);
            }
            assert!(
                kind.load(backend.as_ref(), store, profile.profile_id)
                    .unwrap()
                    .expose_secret()
                    == "original"
            );
        }
    }
}
