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
    let unsaved = config.parent().unwrap().join("sign-in-unsaved");
    adapter.homes().mark_unsaved_sign_in(&profile).unwrap();
    let meta = fs::symlink_metadata(&unsaved).unwrap();
    assert!(meta.is_file() && meta.len() == 0);
    assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
    fs::write(config.join("refuse"), "").unwrap();
    assert!(
        adapter
            .discard_new_profile(&profile, &StoredProfile(None))
            .await
            .is_err()
    );
    assert!(marker.exists() && config.exists() && backend.read_secret(&key).unwrap().is_some());
    fs::remove_file(&marker).unwrap();
    assert!(
        adapter
            .retry_unsaved_logouts(|_| std::future::ready(Ok(false)))
            .await
            .is_err()
    );
    assert!(marker.exists() && unsaved.exists() && config.exists());
    fs::remove_file(config.join("refuse")).unwrap();
    fs::remove_file(&marker).unwrap();
    assert!(
        adapter
            .retry_unsaved_logouts(|_| std::future::ready(Err(AdapterPortError::Unavailable)))
            .await
            .is_err()
    );
    assert!(config.exists() && !marker.exists());
    adapter
        .retry_unsaved_logouts(|_| std::future::ready(Ok(false)))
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

#[tokio::test]
async fn recovery_leaves_unmarked_logins_intact_and_clears_only_a_saved_marker() {
    let (_tmp, root, default) = private_root();
    let homes = ClaudeHomeManager::for_router_root(&root, default).unwrap();
    let profiles = [personal(1, 1), personal(2, 1)];
    let configs = profiles
        .each_ref()
        .map(|p| homes.prepare_profile_home(p).unwrap().config_dir);
    for (i, path) in configs.iter().enumerate() {
        fs::write(path.join("login"), format!("login-{i}")).unwrap();
    }
    let attempted = root.join("attempted");
    let program = root.join("fixture");
    fs::write(
        &program,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", attempted.display()),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let clock = manual_clock();
    let cli = crate::NativeClaudeCli::new(program, clock.clone(), Duration::from_secs(5), vec![]);
    let adapter = ClaudeAccountAdapter::new(
        homes,
        cli,
        Arc::new(MemorySecretCustodyBackend::default()),
        CustodyStoreId::generate(12).unwrap(),
        clock,
    );
    fn files(dir: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
        let mut contents = std::collections::BTreeMap::new();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                contents.insert(path.clone(), vec![]);
                contents.extend(files(&path));
            } else {
                contents.insert(path.clone(), fs::read(path).unwrap());
            }
        }
        contents
    }
    let snapshot = || configs.each_ref().map(|p| files(p.parent().unwrap()));
    let before = snapshot();
    adapter
        .retry_unsaved_logouts(|_| std::future::ready(Ok(false)))
        .await
        .unwrap();
    assert!(!attempted.exists());
    assert_eq!(snapshot(), before);
    // Crash after committing a row but before removing the marker.
    adapter.homes().mark_unsaved_sign_in(&profiles[0]).unwrap();
    adapter
        .retry_unsaved_logouts(|id| std::future::ready(Ok(id == profiles[0].profile_id)))
        .await
        .unwrap();
    assert!(!attempted.exists());
    assert_eq!(snapshot(), before);
    let link = configs[1].parent().unwrap().join("sign-in-unsaved");
    std::os::unix::fs::symlink(configs[1].join("login"), &link).unwrap();
    assert!(adapter.homes().mark_unsaved_sign_in(&profiles[1]).is_err());
    assert!(
        adapter
            .homes()
            .clear_unsaved_sign_in(profiles[1].profile_id)
            .is_err()
    );
    adapter
        .retry_unsaved_logouts(|_| std::future::ready(Ok(false)))
        .await
        .unwrap();
    assert!(link.is_symlink() && !attempted.exists());
    assert_eq!(fs::read(configs[1].join("login")).unwrap(), b"login-1");
}
