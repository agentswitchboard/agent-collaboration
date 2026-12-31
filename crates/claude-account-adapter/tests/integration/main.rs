#![cfg(test)]
//! Exercises the adapter at its public ports with synthetic identities.
mod home_safety;
mod keychain_timeout;
mod native_cli;
mod setup_token_restart;

use claude_account_adapter::{ClaudeAccountAdapter, ClaudeHomeManager, NativeClaudeCli};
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

fn person(seed: u8) -> PersonId {
    String::from(AccountProfileId::new_v7(2, [seed; 10]))
        .parse()
        .unwrap()
}

fn personal(seed: u8, owner: u8) -> AccountProfile {
    AccountProfile {
        profile_id: AccountProfileId::new_v7(1, [seed; 10]),
        label: format!("claude-{seed}").try_into().unwrap(),
        harness: AccountHarnessKind::Claude,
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

struct Fixture {
    _dir: tempfile::TempDir,
    base: PathBuf,
    root: PathBuf,
    default_home: PathBuf,
}

fn private(path: &Path) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().to_path_buf();
        private(&base);
        let root = base.join("router");
        std::fs::create_dir(&root).unwrap();
        private(&root);
        let default_home = base.join(".claude");
        Self {
            _dir: dir,
            base,
            root,
            default_home,
        }
    }

    fn homes(&self) -> ClaudeHomeManager {
        ClaudeHomeManager::for_router_root(&self.root, self.default_home.clone()).unwrap()
    }

    fn custody(&self) -> Arc<SealedFileCustodyBackend> {
        Arc::new(SealedFileCustodyBackend::open(self.base.join("custody"), 1).unwrap())
    }

    /// A stand-in `claude` that records its environment and answers like 2.1.356.
    fn fake_claude(&self) -> PathBuf {
        let path = self.base.join("claude");
        let record = self.base.join("probe-env");
        let script = format!(
            r#"#!/bin/sh
/usr/bin/env > '{record}'
if [ "$1 $2 $3" != "auth status --json" ]; then exit 2; fi
if [ -n "$CLAUDE_CODE_OAUTH_TOKEN" ]; then
  printf '{{"loggedIn":true,"authMethod":"oauth_token","apiProvider":"firstParty","configDirectory":"%s"}}\n' "$CLAUDE_CONFIG_DIR"
else
  printf '{{"loggedIn":false,"authMethod":"none","apiProvider":"firstParty","configDirectory":"%s","loginExpiresAt":null}}\n' "$CLAUDE_CONFIG_DIR"
fi
"#,
            record = record.display()
        );
        std::fs::write(&path, script).unwrap();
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

    fn adapter(
        &self,
        custody: Arc<SealedFileCustodyBackend>,
        clock: Arc<router_clock::ManualClock>,
        ambient: Vec<(String, String)>,
    ) -> ClaudeAccountAdapter<NativeClaudeCli, HeldVaultCustodyPort> {
        let store = custody.store_id();
        ClaudeAccountAdapter::new(
            self.homes(),
            NativeClaudeCli::new(
                self.fake_claude(),
                clock.clone(),
                Duration::from_secs(10),
                ambient,
            ),
            custody,
            store,
            HeldVaultCustodyPort,
            clock,
        )
    }
}

fn manual_clock() -> Arc<router_clock::ManualClock> {
    Arc::new(router_clock::ManualClock::new(
        "2030-01-01T00:00:00Z".parse().unwrap(),
    ))
}

/// `integration::native_cli` names the case `native_cli::<case>` inside this binary.
fn child_selector(caller_module: &str, case: &str) -> String {
    let relative = caller_module
        .split_once("::")
        .map_or(caller_module, |(_, path)| path);
    format!("{relative}::{case}")
}
