use super::HarnessDefaultHomes;
use crate::harness_accounts_startup::HARNESS_TOKEN_CUSTODY;
use std::{fs, os::unix::fs::PermissionsExt};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, CreditUsagePolicy, HarnessAuthMethod,
    ProfileAdminStatus,
};

#[tokio::test]
async fn prepare_profile_home_for_claude_never_opens_token_custody() {
    check_custody_free_sync(AccountHarnessKind::Claude).await;
}

#[tokio::test]
async fn prepare_profile_home_for_antigravity_never_opens_token_custody() {
    check_custody_free_sync(AccountHarnessKind::Antigravity).await;
}

async fn check_custody_free_sync(harness: AccountHarnessKind) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let homes = HarnessDefaultHomes::beside_codex_home(&root.join(".codex")).unwrap();
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let profile = AccountProfile {
        profile_id: AccountProfileId::new_v7(1, [1; 10]),
        label: "local-sync".to_owned().try_into().unwrap(),
        harness,
        owner_person_id: String::from(AccountProfileId::new_v7(1, [2; 10]))
            .parse()
            .unwrap(),
        auth_method: HarnessAuthMethod::ApiKey,
        local_principal_digest: None,
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        principal_slot_id: None,
    };
    let custody = root.join(HARNESS_TOKEN_CUSTODY);
    homes
        .clone()
        .prepare_profile_home(root.clone(), &profile, clock.clone())
        .await
        .unwrap();
    assert!(!custody.try_exists().unwrap(), "sync created token custody");

    // A regular file makes opening this path as a custody store impossible.
    fs::write(&custody, b"untouched").unwrap();
    homes
        .prepare_profile_home(root, &profile, clock)
        .await
        .unwrap();
    assert_eq!(fs::read(custody).unwrap(), b"untouched");
}
