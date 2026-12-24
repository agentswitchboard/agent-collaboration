#![expect(
    clippy::unwrap_used,
    reason = "Abort the fixture on invalid setup or unexpected results."
)]
use grok_account_adapter::{
    CliOutput, GrokAccountAdapter, GrokAdapterError as Error, GrokCliPort, GrokProfileHome,
    GrokProfileHomeManager, SystemGrokCliPort,
};
use router_clock::ManualClock;
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    sync::Arc,
};
use switchboard_account_contracts::{
    AccountCredentialCustodyPort, AccountDirectoryLockPort, AccountHarnessKind, AccountProfile,
    AccountProfileId, AdapterPortError, CommercialCredentialDelivery, CommercialLeaseOutcome,
    CredentialClass, DoorEpoch, HarnessAccountAdapter, LaunchMode, LeaseId, PersonId,
    PrincipalSlotId, ProfileAdminStatus, ProfileHomeKind,
};
use switchboard_credential_custody::{
    CoreDataKeyCustody, DataKeyCreation, HarnessToken, HarnessTokenSealer, HeldVaultCustodyPort,
    SealedFileCustodyBackend,
};
use zeroize::Zeroizing;

fn id(n: u8) -> AccountProfileId {
    AccountProfileId::new_v7(1, [n; 10])
}
fn owner() -> PersonId {
    String::from(id(2)).parse().unwrap()
}
fn profile() -> AccountProfile {
    AccountProfile {
        profile_id: id(1),
        label: "fixture".to_owned().try_into().unwrap(),
        harness: AccountHarnessKind::GrokBuild,
        home: ProfileHomeKind::ManagedIsolated,
        credential: CredentialClass::Personal {
            owner_person_id: owner(),
        },
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        principal_slot_id: Some(PrincipalSlotId::new_v7(1, [3; 10])),
    }
}
fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    (temp, root)
}
fn homes(root: &Path) -> GrokProfileHomeManager {
    GrokProfileHomeManager::new(root, root.parent().unwrap()).unwrap()
}
fn adapter<V: AccountCredentialCustodyPort + Send + Sync>(
    root: &Path,
    vault: V,
) -> GrokAccountAdapter<SystemGrokCliPort, V> {
    adapter_with_cli(root, vault, SystemGrokCliPort)
}

fn adapter_with_cli<V: AccountCredentialCustodyPort + Send + Sync, C: GrokCliPort>(
    root: &Path,
    vault: V,
    cli: C,
) -> GrokAccountAdapter<C, V> {
    adapter_with_executable(root, vault, cli, Path::new("/usr/bin/false"))
}

fn adapter_with_executable<V: AccountCredentialCustodyPort + Send + Sync, C: GrokCliPort>(
    root: &Path,
    vault: V,
    cli: C,
    executable: &Path,
) -> GrokAccountAdapter<C, V> {
    let backend = Arc::new(SealedFileCustodyBackend::open(root.join("custody"), 100).unwrap());
    let sealer = HarnessTokenSealer::from_key(
        CoreDataKeyCustody::new(backend.as_ref(), backend.store_id())
            .load(DataKeyCreation::MayCreate)
            .unwrap(),
    );
    GrokAccountAdapter::new(
        homes(root),
        Arc::new(ManualClock::new(
            chrono::DateTime::from_timestamp_millis(100).unwrap(),
        )),
        executable.to_owned(),
        cli,
        vault,
        backend,
        Arc::new(sealer),
    )
    .with_requester(owner())
}

struct PrincipalCli(&'static [u8]);

impl GrokCliPort for PrincipalCli {
    async fn probe_auth_status(&self, _: &GrokProfileHome, _: &Path) -> CliOutput {
        Ok(Zeroizing::new(self.0.to_vec()))
    }

    async fn probe_usage_json(&self, _: &GrokProfileHome, _: &Path) -> CliOutput {
        if self.0.is_empty() {
            return Err(Error::Unavailable);
        }
        Ok(Zeroizing::new(self.0.to_vec()))
    }

    async fn start_device_login(&self, _: &GrokProfileHome, _: &Path) -> CliOutput {
        Err(Error::Unavailable)
    }
}

#[tokio::test]
async fn principal_mismatch_preserves_the_first_binding_across_reopen() {
    check_principal_binding(0o700).await;
}

#[tokio::test]
async fn principal_mismatch_on_0755_router_root() {
    check_principal_binding(0o755).await;
}

async fn check_principal_binding(root_mode: u32) {
    use switchboard_account_contracts::{AuthProbeResult as Auth, LocalPrincipalDigest};
    let (_dir, root) = fixture();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(root_mode)).unwrap();
    let profile = profile();
    let alice =
        br#"{"status":"authenticated","isAuthenticated":true,"email":"alice@example.invalid"}"#;
    let bob = br#"{"status":"authenticated","isAuthenticated":true,"email":"bob@example.invalid"}"#;
    let probe = |bytes| adapter_with_cli(&root, HeldVaultCustodyPort, PrincipalCli(bytes));
    let original = probe(alice);
    let first = original.probe_auth(&profile).await.unwrap();
    let cli_home = homes(&root).prepare_profile_home(&profile).unwrap();
    let file_name = ".switchboard-principal.sealed.v1";
    assert!(!cli_home.root().join(file_name).exists());
    let bindings = root.join("harness-principal-bindings/grok");
    let binding = bindings
        .join(String::from(profile.profile_id))
        .join(file_name);
    for dir in [
        root.join("harness-principal-bindings"),
        bindings.clone(),
        bindings.join(String::from(profile.profile_id)),
    ] {
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o7777, 0o700);
    }
    let ciphertext = std::fs::read(&binding).unwrap();
    assert_eq!(
        binding.metadata().unwrap().permissions().mode() & 0o7777,
        0o600
    );
    assert!(!String::from_utf8_lossy(&ciphertext).contains("alice@example.invalid"));
    let expected = LocalPrincipalDigest::try_from("alice@example.invalid".to_owned()).unwrap();
    let observed = LocalPrincipalDigest::try_from("bob@example.invalid".to_owned()).unwrap();
    assert_ne!(expected, observed);
    assert!(
        matches!(&first, Auth::Authenticated { local_digest, .. } if local_digest == &expected)
    );
    assert_eq!(original.probe_auth(&profile).await.unwrap(), first);
    drop(original);
    std::fs::remove_dir_all(cli_home.root()).unwrap();
    assert!(binding.is_file());

    let switched = probe(bob);
    let mismatch = switched.probe_auth(&profile).await.unwrap();
    assert_eq!(mismatch, Auth::PrincipalMismatch { expected, observed });
    assert!(!format!("{mismatch:?}").contains("@example.invalid"));
    assert_eq!(switched.probe_auth(&profile).await.unwrap(), mismatch);
    assert_eq!(std::fs::read(&binding).unwrap(), ciphertext);
    assert_eq!(probe(alice).probe_auth(&profile).await.unwrap(), first);

    let mut sibling = profile.clone();
    sibling.profile_id = id(7);
    assert!(matches!(
        switched.probe_auth(&sibling).await.unwrap(),
        Auth::Authenticated { .. }
    ));
    let sibling_binding = bindings
        .join(String::from(sibling.profile_id))
        .join(file_name);
    std::fs::copy(&sibling_binding, &binding).unwrap();
    assert_eq!(
        switched.probe_auth(&profile).await.unwrap(),
        Auth::Unavailable
    );
}

#[tokio::test]
async fn headless_refusal_is_distinct_from_invalid_quota_json() {
    let (_dir, root) = fixture();
    let p = profile();
    let probe = |bytes| adapter_with_cli(&root, HeldVaultCustodyPort, PrincipalCli(bytes));
    let refusal=probe(b"Error: `grok usage` can't show your plan's usage here yet. Run /usage inside grok instead.");
    assert_eq!(
        refusal.probe_quota(&p).await,
        Err(AdapterPortError::NotSupported)
    );
    assert!(!refusal.policy().supports_quota_telemetry);
    assert_eq!(
        probe(b"").probe_quota(&p).await,
        Err(AdapterPortError::Unavailable)
    );
    assert_eq!(
        refusal.probe_auth(&p).await.unwrap(),
        switchboard_account_contracts::AuthProbeResult::Unavailable
    );
    for bytes in [
        b"{".as_slice(),
        br#"{"weekly":{}}"#,
        br#"{"error":"can't show your plan's usage here yet"}"#,
    ] {
        assert_eq!(
            probe(bytes).probe_quota(&p).await,
            Err(AdapterPortError::Unavailable)
        );
    }
    let health = probe(br#"{"weekly":{"used_percent":27}}"#)
        .probe_quota(&p)
        .await
        .unwrap();
    assert_eq!(health.windows.first().unwrap().used_percent(), 27);
}

#[tokio::test]
async fn system_cli_distinguishes_headless_usage_refusal_from_other_exit_one_errors() {
    const REFUSAL: &str = "Error: `grok usage` can't show your plan's usage here yet. Run /usage inside grok instead.";
    let (_dir, root) = fixture();
    let profile = profile();
    for (case, message, stream, expected) in [
        ("stderr-refusal", REFUSAL, 2, AdapterPortError::NotSupported),
        (
            "stderr-timeout",
            "Error: network timeout",
            2,
            AdapterPortError::Unavailable,
        ),
        ("stdout-refusal", REFUSAL, 1, AdapterPortError::NotSupported),
    ] {
        let executable = root.join(case);
        // Single-quote the diagnostic so the shell never evaluates the backticks.
        let quoted = message.replace('\'', "'\\''");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" \"$2\" > \"$0.args\"\nprintf '%s\\n' '{quoted}' >&{stream}\nexit 1\n"
        );
        std::fs::write(&executable, script).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let adapter =
            adapter_with_executable(&root, HeldVaultCustodyPort, SystemGrokCliPort, &executable);

        let quota = adapter.probe_quota(&profile).await;

        assert_eq!(
            std::fs::read_to_string(root.join(format!("{case}.args"))).unwrap(),
            "usage\n--json\n",
            "{case}"
        );
        assert_eq!(quota, Err(expected), "{case}");
        assert_eq!(
            adapter.probe_auth(&profile).await.unwrap(),
            switchboard_account_contracts::AuthProbeResult::Unavailable,
            "{case}"
        );
    }
}

#[tokio::test]
async fn quota_alone_cannot_authenticate_a_principal() {
    let (_dir, root) = fixture();
    let cli = PrincipalCli(br#"{"weekly":{"used_percent":10}}"#);
    let probe = adapter_with_cli(&root, HeldVaultCustodyPort, cli);
    let profile = profile();
    assert_eq!(
        probe.probe_auth(&profile).await.unwrap(),
        switchboard_account_contracts::AuthProbeResult::Unavailable
    );
    let home = homes(&root).prepare_profile_home(&profile).unwrap();
    assert!(!root.join("harness-principal-bindings").exists());
    assert!(
        !home
            .root()
            .join(".switchboard-principal.sealed.v1")
            .exists()
    );
}

#[tokio::test]
async fn only_managed_homes_are_private_and_exclusively_locked() {
    let (_dir, root) = fixture();
    let manager = homes(&root);
    let mut p = profile();
    let home = manager.prepare_profile_home(&p).unwrap();
    assert_eq!(
        home.root(),
        root.join("harness-profiles/grok").join(String::from(id(1)))
    );
    for dir in [
        home.root().to_owned(),
        home.xdg_config(),
        home.xdg_data(),
        root.join("s"),
    ] {
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o7777, 0o700);
    }
    let lock = manager.lock_directory(&p).await.unwrap();
    assert!(manager.lock_directory(&p).await.is_err());
    drop(lock);
    let _lock = manager.lock_directory(&p).await.unwrap();
    p.home = ProfileHomeKind::DefaultHome;
    assert_eq!(manager.prepare_profile_home(&p), Err(Error::OutsideScope));
    p.home = ProfileHomeKind::ManagedIsolated;
    p.harness = AccountHarnessKind::Codex;
    assert_eq!(manager.prepare_profile_home(&p), Err(Error::OutsideScope));
    assert!(GrokProfileHomeManager::new(&root, &root).is_err());
    assert!(GrokProfileHomeManager::new(&root.join(".."), &root).is_err());
    let next = home.root().parent().unwrap().join(String::from(id(4)));
    symlink(home.root(), &next).unwrap();
    p = profile();
    p.profile_id = id(4);
    assert_eq!(
        manager.prepare_profile_home(&p),
        Err(Error::UnsafeDirectory)
    );
    std::fs::set_permissions(home.xdg_data(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        manager.prepare_profile_home(&profile()),
        Err(Error::UnsafeDirectory)
    );
}
#[test]
fn leader_paths_are_distinct_and_bounded_including_the_daemon_suffix() {
    let (_dir, root) = fixture();
    let mut p = profile();
    let first = homes(&root)
        .prepare_profile_home(&p)
        .unwrap()
        .leader_socket();
    p.profile_id = id(2);
    let other = homes(&root)
        .prepare_profile_home(&p)
        .unwrap()
        .leader_socket();
    assert_ne!(first, other);
    assert!(first.starts_with(root.join("s")));
    assert!(first.as_os_str().len() + 7 <= 103);
    assert_eq!(first.file_name().unwrap().len(), 23);
    let long = root.join("x".repeat(104));
    std::fs::create_dir(&long).unwrap();
    assert_eq!(
        homes(&long).prepare_profile_home(&p),
        Err(Error::SocketPathTooLong)
    );
}

struct SuspendedLease;
impl AccountCredentialCustodyPort for SuspendedLease {
    fn acquire_commercial_lease<'a>(
        &'a self,
        _: &'a AccountProfile,
    ) -> switchboard_account_contracts::CommercialLeaseFuture<'a> {
        Box::pin(async move { std::future::pending().await })
    }
}

#[tokio::test]
async fn cancelling_a_pending_lease_fences_the_start_and_releases_the_directory() {
    use std::task::{Context, Poll, Waker};
    let (_temp, root) = fixture();
    let mut p = profile();
    p.credential = CredentialClass::OrgCommercial {
        organization_id: "fixture".into(),
        workspace_id: String::from(id(8)).parse().unwrap(),
    };
    let coordinator = grok_account_adapter::GrokSessionCoordinator::new(
        adapter(&root, SuspendedLease),
        std::time::Duration::from_secs(1),
    );
    let session = workspace_ids::SessionRef {
        machine_id: String::from(id(1)).parse().unwrap(),
        session_id: "pending".parse().unwrap(),
    };
    let person = owner();
    let mut task = Box::pin(coordinator.prepare_session(&p, &person, &session, LaunchMode::Create));
    assert!(matches!(
        task.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Pending
    ));
    assert_eq!(
        coordinator.runtime_status(p.profile_id).unwrap(),
        (false, None)
    );
    assert!(homes(&root).lock_directory(&p).await.is_err());
    drop(task);
    assert_eq!(
        coordinator.runtime_status(p.profile_id).unwrap(),
        (false, Some(1100))
    );
    let _reacquired = homes(&root).lock_directory(&p).await.unwrap();
}

struct Lease(i64);
impl AccountCredentialCustodyPort for Lease {
    fn acquire_commercial_lease<'a>(
        &'a self,
        p: &'a AccountProfile,
    ) -> switchboard_account_contracts::CommercialLeaseFuture<'a> {
        Box::pin(async move {
            assert!(matches!(
                p.credential,
                CredentialClass::OrgCommercial { .. }
            ));
            Ok(CommercialLeaseOutcome::Active {
                lease_id: LeaseId::new_v7(1, [4; 10]),
                expires_at_ms: self.0,
                delivery: CommercialCredentialDelivery::DirectApiKeyLease {
                    env_vars: Zeroizing::new(vec![(
                        "XAI_API_KEY".into(),
                        "commercial-marker".into(),
                    )]),
                },
            })
        })
    }
}

#[tokio::test]
async fn personal_keys_are_sealed_and_never_use_commercial_custody() {
    let (_dir, root) = fixture();
    let p = profile();
    let a = adapter(&root, Lease(0));
    a.store_personal_api_key(&p, &HarnessToken::copy_from("personal-marker").unwrap())
        .unwrap();
    drop(a);
    let reopened = adapter(&root, Lease(0));
    let epoch = DoorEpoch::initial().next().unwrap();
    let spec = reopened
        .launch_spec(&p, epoch, LaunchMode::Create)
        .await
        .unwrap();
    assert_eq!(spec.door_epoch, epoch);
    assert_eq!(
        spec.arguments,
        vec![
            "--leader-socket".to_owned(),
            spec.home.leader_socket().to_str().unwrap().to_owned()
        ]
    );
    assert!(
        spec.environment
            .entries()
            .iter()
            .any(|(k, v)| k == "XAI_API_KEY" && v == "personal-marker")
    );
    assert!(!format!("{spec:?}").contains("personal-marker"));
    let foreign = String::from(id(5)).parse().unwrap();
    assert!(matches!(
        reopened
            .launch_for(&p, Some(&foreign), epoch, LaunchMode::Create)
            .await,
        Err(Error::OutsideScope)
    ));
    assert!(matches!(
        reopened.extract_oauth_token(&p),
        Err(Error::OAuthExtractionRefused)
    ));
    assert_eq!(
        reopened.probe_auth(&p).await.unwrap(),
        switchboard_account_contracts::AuthProbeResult::Unavailable
    );
    assert!(!reopened.policy().supports_quota_telemetry);
    assert_eq!(
        reopened.probe_quota(&p).await,
        Err(AdapterPortError::Unavailable)
    );
}

#[tokio::test]
async fn active_lease_is_required_and_expiry_is_inclusive() {
    let (_dir, root) = fixture();
    let mut p = profile();
    p.credential = CredentialClass::OrgCommercial {
        organization_id: "fixture".into(),
        workspace_id: String::from(id(8)).parse().unwrap(),
    };
    let epoch = DoorEpoch::initial().next().unwrap();
    assert!(matches!(
        adapter(&root, HeldVaultCustodyPort)
            .launch_for(&p, None, epoch, LaunchMode::Create)
            .await,
        Err(Error::VaultSeamUnavailable)
    ));
    for expires in [99, 100, 101] {
        let result = adapter(&root, Lease(expires))
            .launch_for(&p, None, epoch, LaunchMode::Create)
            .await;
        if expires <= 100 {
            assert_eq!(result.unwrap_err(), Error::LeaseExpired);
        } else {
            let spec = result.unwrap();
            assert!(
                spec.environment
                    .entries()
                    .iter()
                    .any(|(_, v)| v == "commercial-marker")
            );
            assert!(!format!("{spec:?}").contains("commercial-marker"));
        }
    }
}

#[tokio::test]
async fn system_cli_passes_the_required_probe_and_login_arguments() {
    let (_dir, root) = fixture();
    let home = homes(&root).prepare_profile_home(&profile()).unwrap();
    let echo = Path::new("/bin/echo");
    let args = SystemGrokCliPort
        .probe_usage_json(&home, echo)
        .await
        .unwrap();
    assert_eq!(
        std::str::from_utf8(&args).unwrap().trim(),
        format!(
            "usage --json --leader-socket {}",
            home.leader_socket().display()
        )
    );
    let login = SystemGrokCliPort
        .start_device_login(&home, echo)
        .await
        .unwrap();
    assert_eq!(
        std::str::from_utf8(&login).unwrap().trim(),
        format!(
            "login --device-auth --leader-socket {}",
            home.leader_socket().display()
        )
    );
}
