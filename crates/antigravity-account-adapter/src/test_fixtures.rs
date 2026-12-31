//! Shared synthetic identities for this crate's unit tests.
use crate::{AntigravityClock, ClockSleep};
use router_clock::ClockNow as _;
use router_clock::RuntimeClock;
use std::{os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc, time::Duration};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, CredentialClass, PersonId,
    PrincipalSlotId, ProfileAdminStatus, ProfileHomeKind,
};

/// The manual clock seen through this crate's port. The trait is local, so tests may
/// implement it for the foreign manual clock directly.
impl AntigravityClock for router_clock::ManualClock {
    fn now_ms(&self) -> i64 {
        self.utc_now().timestamp_millis()
    }
    fn sleep_for(&self, delay: Duration) -> ClockSleep<'_> {
        RuntimeClock::sleep_for(self, delay)
    }
}

pub(crate) fn id(seed: u8) -> AccountProfileId {
    AccountProfileId::new_v7(1, [seed; 10])
}

pub(crate) fn person(seed: u8) -> PersonId {
    String::from(AccountProfileId::new_v7(2, [seed; 10]))
        .parse()
        .unwrap()
}

pub(crate) fn personal(seed: u8, owner: u8) -> AccountProfile {
    AccountProfile {
        profile_id: id(seed),
        label: format!("antigravity-{seed}").try_into().unwrap(),
        harness: AccountHarnessKind::Antigravity,
        home: ProfileHomeKind::ManagedIsolated,
        credential: CredentialClass::Personal {
            owner_person_id: person(owner),
        },
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        principal_slot_id: Some(PrincipalSlotId::new_v7(1, [seed; 10])),
    }
}

pub(crate) fn commercial(seed: u8) -> AccountProfile {
    AccountProfile {
        credential: CredentialClass::OrgCommercial {
            organization_id: "fixture-org".to_owned(),
            workspace_id: String::from(AccountProfileId::new_v7(3, [seed; 10]))
                .parse()
                .unwrap(),
        },
        ..personal(seed, 1)
    }
}

/// A private router root inside a fresh temporary directory, plus a default Gemini
/// directory beside it.
pub(crate) fn private_root() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("router");
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let default_gemini = base.join(".gemini");
    (dir, root, default_gemini)
}

pub(crate) fn manual_clock() -> Arc<router_clock::ManualClock> {
    Arc::new(router_clock::ManualClock::new(
        "2030-01-01T00:00:00Z".parse().unwrap(),
    ))
}

/// Whether any regular file below `root` contains `needle`.
pub(crate) fn tree_contains(root: &std::path::Path, needle: &[u8]) -> bool {
    std::fs::read_dir(root).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        let meta = std::fs::symlink_metadata(&path).unwrap();
        if meta.is_dir() {
            tree_contains(&path, needle)
        } else if meta.is_file() {
            std::fs::read(&path)
                .unwrap()
                .windows(needle.len())
                .any(|w| w == needle)
        } else {
            false
        }
    })
}
