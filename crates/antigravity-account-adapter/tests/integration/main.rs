#![cfg(test)]
//! Exercises the adapter at its public ports with synthetic identities.
mod api_key_restart;
mod home_safety;
mod native_cli;
mod oauth_refusal;
mod principal_binding;

use antigravity_account_adapter::{
    AntigravityAccountAdapter, AntigravityClock, AntigravityHomeManager, ClockSleep,
    NativeAntigravityCli,
};
use router_clock::ClockNow as _;
use router_clock::{ManualClock, RuntimeClock};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, CredentialClass, PersonId,
    PrincipalSlotId, ProfileAdminStatus, ProfileHomeKind,
};
use switchboard_credential_custody::{HeldVaultCustodyPort, SealedFileCustodyBackend};

/// The manual clock seen through the adapter's chrono-free clock port.
struct TestClock(Arc<ManualClock>);
impl AntigravityClock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.utc_now().timestamp_millis()
    }
    fn sleep_for(&self, delay: Duration) -> ClockSleep<'_> {
        RuntimeClock::sleep_for(&*self.0, delay)
    }
}

fn manual_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()))
}

fn port(clock: &Arc<ManualClock>) -> Arc<dyn AntigravityClock> {
    Arc::new(TestClock(clock.clone()))
}

fn person(seed: u8) -> PersonId {
    String::from(AccountProfileId::new_v7(2, [seed; 10]))
        .parse()
        .unwrap()
}

fn personal(seed: u8, owner: u8) -> AccountProfile {
    AccountProfile {
        profile_id: AccountProfileId::new_v7(1, [seed; 10]),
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

fn commercial(seed: u8) -> AccountProfile {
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

type NativeAdapter = AntigravityAccountAdapter<NativeAntigravityCli, HeldVaultCustodyPort>;

struct Fixture {
    _dir: tempfile::TempDir,
    base: PathBuf,
    root: PathBuf,
    default_gemini: PathBuf,
}

fn private(path: &Path) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        private(&base);
        let root = base.join("router");
        std::fs::create_dir(&root).unwrap();
        private(&root);
        let default_gemini = base.join(".gemini");
        Self {
            _dir: dir,
            base,
            root,
            default_gemini,
        }
    }

    fn homes(&self) -> AntigravityHomeManager {
        AntigravityHomeManager::for_router_root(&self.root, self.default_gemini.clone()).unwrap()
    }

    fn custody(&self) -> Arc<SealedFileCustodyBackend> {
        Arc::new(SealedFileCustodyBackend::open(self.base.join("custody"), 1).unwrap())
    }

    /// A stand-in `agy` that records its environment and answers like agy 1.6.3: the
    /// login state and usage report come from files the test controls.
    fn fake_agy(&self) -> PathBuf {
        let body = format!(
            r#"/usr/bin/env > '{base}/probe-env'
case "$1 $2" in
  "login --status")
    if [ -f '{base}/signed-in' ]; then
      echo "Signed in as alice@example.com (Google OAuth)."
    else
      echo "Error: not signed in; run 'agy login' to sign in" >&2
      exit 1
    fi ;;
  "usage --json") cat '{base}/usage.json' ;;
  *) exit 2 ;;
esac"#,
            base = self.base.display()
        );
        self.script("agy", &body)
    }

    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.base.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        private(&path);
        path
    }

    fn recorded_env(&self) -> Vec<(String, String)> {
        std::fs::read_to_string(self.base.join("probe-env"))
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .collect()
    }

    fn cli(
        &self,
        executable: PathBuf,
        clock: &Arc<ManualClock>,
        ambient: Vec<(String, String)>,
    ) -> NativeAntigravityCli {
        NativeAntigravityCli::new(executable, port(clock), Duration::from_secs(10), ambient)
    }

    fn adapter(
        &self,
        custody: Arc<SealedFileCustodyBackend>,
        clock: &Arc<ManualClock>,
        ambient: Vec<(String, String)>,
    ) -> NativeAdapter {
        let store = custody.store_id();
        AntigravityAccountAdapter::new(
            self.homes(),
            self.cli(self.fake_agy(), clock, ambient),
            custody,
            store,
            HeldVaultCustodyPort,
            port(clock),
        )
    }
}

/// `integration::native_cli` names the case `native_cli::<case>` inside this binary.
fn child_selector(caller_module: &str, case: &str) -> String {
    let relative = caller_module
        .split_once("::")
        .map_or(caller_module, |(_, path)| path);
    format!("{relative}::{case}")
}
