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
    AccountDirectoryLockPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    AdapterPortError, DoorEpoch, HarnessAccountAdapter, HarnessAuthMethod, LaunchMode, PersonId,
    PrincipalSlotId, ProfileAdminStatus,
};
use switchboard_credential_custody::{
    CoreDataKeyCustody, DataKeyCreation, HarnessToken, HarnessTokenSealer, SealedFileCustodyBackend,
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
        owner_person_id: owner(),
        auth_method: HarnessAuthMethod::OAuth,
        local_principal_digest: None,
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
fn adapter(root: &Path) -> GrokAccountAdapter<SystemGrokCliPort> {
    adapter_with_cli(root, SystemGrokCliPort)
}

fn adapter_with_cli<C: GrokCliPort>(root: &Path, cli: C) -> GrokAccountAdapter<C> {
    adapter_with_executable(root, cli, Path::new("/usr/bin/false"))
}

fn adapter_with_executable<C: GrokCliPort>(
    root: &Path,
    cli: C,
    executable: &Path,
) -> GrokAccountAdapter<C> {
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
async fn probe_checks_the_current_profile_digest_and_requires_a_principal_slot() {
    use switchboard_account_contracts::{AuthProbeResult as Auth, LocalPrincipalDigest};
    let (_dir, root) = fixture();
    let mut account = profile();
    let cli = PrincipalCli(
        br#"{"status":"authenticated","isAuthenticated":true,"email":"bob@example.invalid"}"#,
    );
    let adapter = adapter_with_cli(&root, cli);
    let alice = LocalPrincipalDigest::try_from("alice@example.invalid".to_owned()).unwrap();
    let bob = LocalPrincipalDigest::try_from("bob@example.invalid".to_owned()).unwrap();
    let authenticated = Auth::Authenticated {
        local_digest: bob.clone(),
        principal_slot_id: account.principal_slot_id.unwrap(),
        auth_mode: "cli".to_owned(),
        plan_type: None,
    };
    assert_eq!(adapter.probe_auth(&account).await.unwrap(), authenticated);

    account.local_principal_digest = Some(alice.clone());
    let mismatch = adapter.probe_auth(&account).await.unwrap();
    assert_eq!(
        mismatch,
        Auth::PrincipalMismatch {
            expected: alice,
            observed: bob.clone()
        }
    );
    assert!(!format!("{mismatch:?}").contains("@example.invalid"));
    account.local_principal_digest = Some(bob);
    assert_eq!(adapter.probe_auth(&account).await.unwrap(), authenticated);
    account.principal_slot_id = None;
    assert_eq!(
        adapter.probe_auth(&account).await.unwrap(),
        Auth::Unavailable
    );
}

#[tokio::test]
async fn headless_refusal_is_distinct_from_invalid_quota_json() {
    let (_dir, root) = fixture();
    let p = profile();
    let probe = |bytes| adapter_with_cli(&root, PrincipalCli(bytes));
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
        let adapter = adapter_with_executable(&root, SystemGrokCliPort, &executable);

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
    let probe = adapter_with_cli(&root, cli);
    let profile = profile();
    assert_eq!(
        probe.probe_auth(&profile).await.unwrap(),
        switchboard_account_contracts::AuthProbeResult::Unavailable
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

#[test]
fn skill_roots_accept_shared_directories_and_follow_user_symlinks() {
    let (_dir, root) = fixture();
    let ambient = root.join("user");
    let router = root.join("r");
    std::fs::create_dir(&router).unwrap();
    std::fs::set_permissions(&router, std::fs::Permissions::from_mode(0o700)).unwrap();
    let shared = ambient.join(".agents/skills");
    std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
    let target = ambient.join("shared");
    std::fs::create_dir(&target).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o775)).unwrap();
    symlink(&target, &shared).unwrap();

    let manager = GrokProfileHomeManager::new(&router, &ambient).unwrap();
    let account = profile();
    let home = manager.prepare_profile_home(&account).unwrap();
    let mut expected = vec![home.skills_dir()];
    for path in &expected {
        assert!(path.is_dir());
        let original = path.with_extension("original");
        std::fs::rename(path, &original).unwrap();
        symlink(&target, path).unwrap();
    }
    expected.push(shared);

    assert_eq!(
        manager.profile_skill_read_only_roots(&account).unwrap(),
        expected
    );
    assert_eq!(
        target.metadata().unwrap().permissions().mode() & 0o777,
        0o775
    );
}

#[test]
fn cancelling_a_pending_key_read_fences_the_start_and_releases_the_directory() {
    use std::task::{Context, Poll, Waker};

    let (_temp, root) = fixture();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        // Hold the only blocking worker so the sealed-key read stays queued until cancellation.
        let (release, hold) = tokio::sync::oneshot::channel::<()>();
        let worker = tokio::task::spawn_blocking(move || hold.blocking_recv());
        let p = AccountProfile {
            auth_method: HarnessAuthMethod::ApiKey,
            ..profile()
        };
        let coordinator = grok_account_adapter::GrokSessionCoordinator::new(
            adapter(&root),
            std::time::Duration::from_secs(1),
        );
        let session = workspace_ids::SessionRef {
            machine_id: String::from(id(1)).parse().unwrap(),
            session_id: "pending".parse().unwrap(),
        };
        let person = owner();
        let mut task =
            Box::pin(coordinator.prepare_session(&p, &person, &session, LaunchMode::Create));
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
        release.send(()).unwrap();
        worker.await.unwrap().unwrap();
    });
}

#[tokio::test]
async fn sealed_api_key_survives_reopen_and_is_restricted_to_the_owner() {
    let (_dir, root) = fixture();
    let p = AccountProfile {
        auth_method: HarnessAuthMethod::ApiKey,
        ..profile()
    };
    let a = adapter(&root);
    a.store_personal_api_key(&p, &HarnessToken::copy_from("personal-marker").unwrap())
        .unwrap();
    drop(a);
    let foreign = String::from(id(5)).parse::<PersonId>().unwrap();
    let reopened = adapter(&root).with_requester(foreign.clone());
    let epoch = DoorEpoch::initial().next().unwrap();
    let spec = reopened
        .launch_spec(&p, &owner(), epoch, LaunchMode::Create)
        .await
        .unwrap();
    assert_eq!(spec.door_epoch, epoch);
    let entry = |name: &str| {
        spec.environment
            .entries()
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(entry("HOME"), std::env::var("HOME").ok().as_deref());
    assert_eq!(entry("PATH"), std::env::var("PATH").ok().as_deref());
    assert_eq!(entry("GROK_HOME"), spec.home.root().to_str());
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
    assert!(matches!(
        reopened
            .launch_spec(&p, &foreign, epoch, LaunchMode::Create)
            .await,
        Err(AdapterPortError::Unavailable)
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
async fn launch_requires_the_profile_auth_method_and_owner() {
    let (_dir, root) = fixture();
    let adapter = adapter(&root);
    let epoch = DoorEpoch::initial().next().unwrap();
    let oauth = profile();
    let key = HarnessToken::copy_from("api-key").unwrap();
    assert_eq!(
        adapter.store_personal_api_key(&oauth, &key),
        Err(Error::OutsideScope)
    );
    let foreign = String::from(id(5)).parse().unwrap();
    assert!(matches!(
        adapter
            .launch_spec(&oauth, &foreign, epoch, LaunchMode::Create)
            .await,
        Err(AdapterPortError::Unavailable)
    ));
    assert!(!root.join("harness-profiles").exists());
    let launch = adapter
        .launch_spec(&oauth, &owner(), epoch, LaunchMode::Create)
        .await
        .unwrap();
    assert!(
        !launch
            .environment
            .entries()
            .iter()
            .any(|(k, _)| k == "XAI_API_KEY")
    );

    let coordinator = grok_account_adapter::GrokSessionCoordinator::new(
        adapter,
        std::time::Duration::from_secs(1),
    );
    let session = workspace_ids::SessionRef {
        machine_id: String::from(id(1)).parse().unwrap(),
        session_id: "check-owner".parse().unwrap(),
    };
    assert_eq!(
        coordinator
            .prepare_session(&oauth, &foreign, &session, LaunchMode::Create)
            .await
            .unwrap_err(),
        Error::OutsideScope
    );
    assert_eq!(
        coordinator.runtime_status(oauth.profile_id).unwrap(),
        (true, None)
    );

    for (profile_id, auth_method, expected) in [
        (id(7), HarnessAuthMethod::SetupToken, Error::OutsideScope),
        (id(6), HarnessAuthMethod::ApiKey, Error::Unavailable),
    ] {
        let p = AccountProfile {
            profile_id,
            auth_method,
            ..profile()
        };
        let session = workspace_ids::SessionRef {
            machine_id: String::from(profile_id).parse().unwrap(),
            session_id: "auth-check".parse().unwrap(),
        };
        assert_eq!(
            coordinator
                .prepare_session(&p, &owner(), &session, LaunchMode::Create)
                .await
                .unwrap_err(),
            expected
        );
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
