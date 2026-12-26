#![expect(
    clippy::unwrap_used,
    reason = "Abort the fixture on invalid setup or unexpected results."
)]
use cursor_account_adapter::{
    CliOutput, CursorAccountAdapter, CursorAdapterError as Error, CursorCliPort, CursorProfileHome,
    CursorProfileHomeManager, SystemCursorCliPort,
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
        harness: AccountHarnessKind::Cursor,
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
fn homes(root: &Path) -> CursorProfileHomeManager {
    CursorProfileHomeManager::new(root, root.parent().unwrap()).unwrap()
}
fn adapter(root: &Path) -> CursorAccountAdapter<SystemCursorCliPort> {
    adapter_with_cli(root, SystemCursorCliPort)
}

fn adapter_with_cli<C: CursorCliPort>(root: &Path, cli: C) -> CursorAccountAdapter<C> {
    let backend = Arc::new(SealedFileCustodyBackend::open(root.join("custody"), 100).unwrap());
    let sealer = HarnessTokenSealer::from_key(
        CoreDataKeyCustody::new(backend.as_ref(), backend.store_id())
            .load(DataKeyCreation::MayCreate)
            .unwrap(),
    );
    CursorAccountAdapter::new(
        homes(root),
        Arc::new(ManualClock::new(
            chrono::DateTime::from_timestamp_millis(100).unwrap(),
        )),
        "/usr/bin/false".into(),
        cli,
        backend,
        Arc::new(sealer),
    )
    .with_requester(owner())
}

struct PrincipalCli(&'static [u8]);

impl CursorCliPort for PrincipalCli {
    async fn probe_status_json(&self, _: &CursorProfileHome, _: &Path) -> CliOutput {
        Ok(Zeroizing::new(self.0.to_vec()))
    }

    async fn start_login(&self, _: &CursorProfileHome, _: &Path) -> CliOutput {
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
async fn only_managed_homes_are_private_and_exclusively_locked() {
    let (_dir, root) = fixture();
    let manager = homes(&root);
    let mut p = profile();
    let home = manager.prepare_profile_home(&p).unwrap();
    assert_eq!(
        home.root(),
        root.join("harness-profiles/cursor")
            .join(String::from(id(1)))
    );
    for dir in [home.root().to_owned(), home.xdg_config(), home.xdg_data()] {
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o7777, 0o700);
    }
    let lock = manager.lock_directory(&p).await.unwrap();
    assert!(manager.lock_directory(&p).await.is_err());
    drop(lock);
    let _lock = manager.lock_directory(&p).await.unwrap();
    p.harness = AccountHarnessKind::Codex;
    assert_eq!(manager.prepare_profile_home(&p), Err(Error::OutsideScope));
    assert!(CursorProfileHomeManager::new(&root, &root).is_err());
    assert!(CursorProfileHomeManager::new(&root.join(".."), &root).is_err());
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

    let manager = CursorProfileHomeManager::new(&router, &ambient).unwrap();
    let account = profile();
    let home = manager.prepare_profile_home(&account).unwrap();
    let mut expected = vec![home.skills_dir(), home.plugin_dir()];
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
        let coordinator = cursor_account_adapter::CursorSessionCoordinator::new(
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
    assert_eq!(entry("XDG_CONFIG_HOME"), spec.home.xdg_config().to_str());
    assert_eq!(entry("XDG_DATA_HOME"), spec.home.xdg_data().to_str());
    assert!(
        spec.environment
            .entries()
            .iter()
            .any(|(key, value)| key == "NO_OPEN_BROWSER" && value == "1")
    );
    assert_eq!(
        spec.arguments,
        vec![
            "--plugin-dir".to_owned(),
            spec.home.plugin_dir().to_str().unwrap().to_owned()
        ]
    );
    assert!(
        spec.environment
            .entries()
            .iter()
            .any(|(k, v)| k == "CURSOR_API_KEY" && v == "personal-marker")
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
        Err(AdapterPortError::NotSupported)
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
            .any(|(k, _)| k == "CURSOR_API_KEY")
    );

    let coordinator = cursor_account_adapter::CursorSessionCoordinator::new(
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
    let args = SystemCursorCliPort
        .probe_status_json(&home, echo)
        .await
        .unwrap();
    assert_eq!(
        std::str::from_utf8(&args).unwrap().trim(),
        "status --format json"
    );
    let login = SystemCursorCliPort.start_login(&home, echo).await.unwrap();
    assert_eq!(std::str::from_utf8(&login).unwrap().trim(), "login");
}
