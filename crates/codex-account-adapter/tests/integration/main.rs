#![cfg(test)]
//! Exercises the adapter at its public ports.
mod adoption;
mod home_safety;
mod native_door;
mod simulated_door;
mod skill_projection;

use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, CredentialClass, PrincipalSlotId,
    ProfileAdminStatus, ProfileHomeKind,
};

fn profile(seed: u8) -> AccountProfile {
    AccountProfile {
        profile_id: AccountProfileId::new_v7(1, [seed; 10]),
        label: "fixture".to_owned().try_into().unwrap(),
        harness: AccountHarnessKind::Codex,
        home: ProfileHomeKind::ManagedIsolated,
        credential: CredentialClass::Personal {
            owner_person_id: String::from(AccountProfileId::new_v7(1, [9; 10]))
                .parse()
                .unwrap(),
        },
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        principal_slot_id: Some(PrincipalSlotId::new_v7(1, [seed; 10])),
    }
}

fn fixture_root() -> (tempfile::TempDir, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir_in(".").unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let relative = std::path::PathBuf::from(dir.path().file_name().unwrap());
    (dir, relative)
}

fn manual_clock() -> std::sync::Arc<router_clock::ManualClock> {
    std::sync::Arc::new(router_clock::ManualClock::new(
        "2030-01-01T00:00:00Z".parse().unwrap(),
    ))
}
