use super::*;
use crate::{
    ClaudeAuthStatus, ClaudeCliFuture,
    test_fixtures::{api_key_profile, manual_clock, person, personal, private_root},
};
use switchboard_credential_custody::MemorySecretCustodyBackend;

struct ScriptedCli;
impl ClaudeCliPort for ScriptedCli {
    fn probe_auth_status<'a>(
        &'a self,
        config_dir: &'a Path,
        auth: &'a ClaudeLaunchAuth,
    ) -> ClaudeCliFuture<'a, ClaudeAuthStatus> {
        let status = ClaudeAuthStatus {
            logged_in: true,
            auth_method: match auth {
                ClaudeLaunchAuth::OAuth => "claudeai",
                ClaudeLaunchAuth::SetupToken(_) => "oauth_token",
                ClaudeLaunchAuth::ApiKey(_) => "api_key",
            }
            .to_owned(),
            api_provider: "firstParty".to_owned(),
            email: None,
            org_id: None,
            subscription_type: None,
            login_expires_at_ms: None,
            config_directory: Some(config_dir.to_string_lossy().into_owned()),
        };
        Box::pin(std::future::ready(Ok(status)))
    }
    fn probe_quota<'a>(
        &'a self,
        _: &'a Path,
        _: &'a ClaudeLaunchAuth,
    ) -> ClaudeCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(std::future::ready(Ok(ProfileQuotaHealth::default())))
    }
}

fn adapter() -> (tempfile::TempDir, ClaudeAccountAdapter<ScriptedCli>) {
    let (dir, root, default_home) = private_root();
    let adapter = ClaudeAccountAdapter::new(
        ClaudeHomeManager::for_router_root(&root, default_home).unwrap(),
        ScriptedCli,
        Arc::new(MemorySecretCustodyBackend::default()),
        CustodyStoreId::new_v7_from(1, [5; 10]),
        manual_clock(),
    );
    (dir, adapter)
}

fn epoch() -> DoorEpoch {
    DoorEpoch::initial().next().unwrap()
}

fn setup_profile() -> AccountProfile {
    AccountProfile {
        auth_method: HarnessAuthMethod::SetupToken,
        ..personal(2, 1)
    }
}

#[tokio::test]
async fn claude_advertises_three_onboarding_methods() {
    let (_dir, adapter) = adapter();
    let methods = adapter.onboarding_methods().await.unwrap();
    assert_eq!(
        methods,
        [
            OnboardingMethod::SetupToken,
            OnboardingMethod::BrowserCodePaste,
            OnboardingMethod::NativeApiKey
        ]
    );
    let policy = adapter.policy();
    assert!(policy.supports_extension_projection);
    assert!(policy.supports_quota_telemetry && !policy.supports_device_code_onboarding);
}

#[tokio::test]
async fn only_the_owner_can_launch_and_only_the_declared_method_can_be_sealed() {
    let (dir, adapter) = adapter();
    let secret = HarnessToken::copy_from("test-canary").unwrap();
    for profile in [personal(1, 1), setup_profile(), api_key_profile(3)] {
        let token = adapter.seal_setup_token(&profile, &secret).await;
        let key = adapter.seal_api_key(&profile, &secret).await;
        match profile.auth_method {
            HarnessAuthMethod::OAuth => {
                assert!(matches!(token, Err(Error::AuthMethodMismatch)));
                assert!(matches!(key, Err(Error::AuthMethodMismatch)));
            }
            HarnessAuthMethod::SetupToken => {
                token.unwrap();
                assert!(matches!(key, Err(Error::AuthMethodMismatch)));
                assert!(matches!(
                    adapter.delete_api_key(&profile).await,
                    Err(Error::AuthMethodMismatch)
                ));
            }
            HarnessAuthMethod::ApiKey => {
                key.unwrap();
                assert!(matches!(token, Err(Error::AuthMethodMismatch)));
                assert!(matches!(
                    adapter.delete_setup_token(&profile).await,
                    Err(Error::AuthMethodMismatch)
                ));
            }
        }
        assert!(matches!(
            adapter
                .launch_spec(&profile, &person(2), epoch(), LaunchMode::Create)
                .await,
            Err(AdapterPortError::NotSupported)
        ));
        assert!(
            !adapter
                .homes
                .home_paths(&profile)
                .unwrap()
                .config_dir
                .exists()
        );
        let spec = adapter
            .launch_spec(&profile, &person(1), epoch(), LaunchMode::Create)
            .await
            .unwrap();
        assert_eq!(spec.auth_method, profile.auth_method);
        assert!(!format!("{spec:?}").contains("test-canary"));
        assert!(!crate::test_fixtures::tree_contains(
            dir.path(),
            b"test-canary"
        ));
        assert!(matches!(
            adapter.probe_auth(&profile).await.unwrap(),
            AuthProbeResult::Authenticated { .. }
        ));
    }
}

#[tokio::test]
async fn a_sealed_key_cannot_be_reinterpreted_as_a_setup_token() {
    let (_dir, adapter) = adapter();
    let profile = api_key_profile(2);
    let key = HarnessToken::copy_from("test-key").unwrap();
    adapter.seal_api_key(&profile, &key).await.unwrap();
    assert!(matches!(
        adapter.probe_auth_status(&setup_profile()).await,
        Err(Error::Custody(_))
    ));
    assert!(adapter.delete_api_key(&profile).await.unwrap());
    assert_eq!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::SignedOut
    );
    assert!(matches!(
        adapter.profile_auth(&profile).await,
        Err(Error::MissingCredential)
    ));
    assert!(matches!(
        adapter
            .launch_spec(&profile, &person(1), epoch(), LaunchMode::Create)
            .await,
        Err(AdapterPortError::Unavailable)
    ));
}

#[tokio::test]
async fn a_stored_principal_mismatch_is_not_rebound_on_probe() {
    let (_dir, adapter) = adapter();
    let profile = AccountProfile {
        local_principal_digest: Some("expected".to_owned().try_into().unwrap()),
        ..personal(1, 1)
    };
    assert!(matches!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::PrincipalMismatch { .. }
    ));
}

#[tokio::test]
async fn damaged_workspace_does_not_prevent_account_checks_or_sibling_sync() {
    let (dir, adapter) = adapter();
    let root = dir.path().join("router");
    let account = personal(1, 1);
    use switchboard_account_contracts::{
        WorkspaceSkillBundle, WorkspaceSkillFile, WorkspaceSkillSpec,
    };
    use switchboard_workspace_extensions::skill_projection::{
        sync_workspace_bundle, workspace_skill_bundle_digest,
    };
    let good = "019f0000-0000-7000-8000-000000000011".parse().unwrap();
    let bad = "019f0000-0000-7000-8000-000000000012".parse().unwrap();
    let skills = vec![WorkspaceSkillSpec {
        name: "demo".into(),
        relative_files: vec![WorkspaceSkillFile {
            path: "SKILL.md".into(),
            content: "demo".into(),
        }],
    }];
    let bundle = WorkspaceSkillBundle {
        revision: 2,
        expected_digest: workspace_skill_bundle_digest(&skills).unwrap(),
        skills,
    };
    for id in [&good, &bad] {
        sync_workspace_bundle(&root, id, &bundle).unwrap();
    }
    std::fs::write(
        root.join("workspace-plugins")
            .join(bad.as_str())
            .join("manifest.json"),
        "{}",
    )
    .unwrap();
    let results = adapter.homes.sync_profile(&account).unwrap().workspaces;
    assert!(results.get(&bad).unwrap().is_err());
    assert_eq!(
        results
            .get(&good)
            .unwrap()
            .as_ref()
            .unwrap()
            .observed_digest
            .as_ref(),
        Some(&bundle.expected_digest)
    );
    adapter.prepare_door(&account).await.unwrap();
    adapter.probe_auth(&account).await.unwrap();
    assert!(adapter.workspace_plugin_paths(&bad).is_err());
    assert_eq!(adapter.workspace_plugin_paths(&good).unwrap().len(), 1);
}

#[tokio::test]
async fn check_create_load_and_sync_resume_before_one_minute() {
    use router_clock::RuntimeClock as _;
    use std::time::Duration;
    use switchboard_account_contracts::AccountDirectoryLockPort;
    let clock = manual_clock();
    let (_root, mut adapter) = adapter();
    adapter.clock = clock.clone();
    let account = personal(1, 1);
    let homes = adapter.homes.clone();
    let epoch = DoorEpoch::initial().next().unwrap();
    let create = || {
        adapter.launch_spec(
            &account,
            &account.owner_person_id,
            epoch,
            LaunchMode::Create,
        )
    };
    let held = homes.lock_directory(&account).await.unwrap();
    let session = workspace_ids::SessionRef {
        machine_id: String::from(account.profile_id).parse().unwrap(),
        session_id: "blocked".parse().unwrap(),
    };
    let mut timed = std::pin::pin!(async {
        tokio::join!(
            create(),
            adapter.launch_spec(
                &account,
                &account.owner_person_id,
                epoch,
                LaunchMode::RestorePinned { session }
            ),
            adapter.wait_for_dispatch(&account),
            homes.sync_profile_with_retry(
                &account,
                switchboard_account_contracts::WaitEnd::OneMinute,
                clock.as_ref()
            )
        )
    });
    let deadline = clock.monotonic_now() + Duration::from_secs(60);
    tokio::select! {
        _ = &mut timed => panic!("ended before one minute"),
        () = async {
            while clock.active_waits().iter().filter(|w| w.deadline == deadline).count() < 4 {
                tokio::task::yield_now().await;
            }
        } => {}
    }
    clock.advance(Duration::from_secs(61)).unwrap();
    let (started, restored, prompt, synced) = timed.await;
    let expected = format!(
        "Account {:?} has been in use by another update on this Mac for over a minute. Nothing was started or sent. Try again, choose another account, or close the program that is updating it.",
        account.label.as_str()
    );
    assert_eq!(started.err().unwrap().to_string(), expected);
    assert_eq!(restored.err().unwrap().to_string(), expected);
    assert_eq!(prompt.err().unwrap().to_string(), expected);
    assert_eq!(synced.err().unwrap().to_string(), expected);
    let retry = clock.monotonic_now() + Duration::from_millis(100);
    let mut sync = std::pin::pin!(homes.sync_profile_with_retry(
        &account,
        switchboard_account_contracts::WaitEnd::OneMinute,
        clock.as_ref()
    ));
    tokio::select! {
        _ = &mut sync => panic!("sync bypassed the file lock"),
        () = clock.not_due_check_now(retry) => {}
    }
    let mut check = std::pin::pin!(adapter.probe_auth(&account));
    let mut launch = std::pin::pin!(create());
    let session = workspace_ids::SessionRef {
        machine_id: String::from(account.profile_id).parse().unwrap(),
        session_id: "restore".parse().unwrap(),
    };
    let mut load = std::pin::pin!(adapter.launch_spec(
        &account,
        &account.owner_person_id,
        epoch,
        LaunchMode::RestorePinned { session }
    ));
    let deadline = clock.monotonic_now() + Duration::from_secs(10);
    tokio::select! {
        biased;
        _ = &mut load => panic!("load bypassed sync"),
        _ = &mut check => panic!("probe bypassed sync"),
        _ = &mut launch => panic!("launch bypassed sync"),
        () = std::future::ready(()) => {}
    }
    assert_eq!(
        clock
            .active_waits()
            .iter()
            .filter(|w| w.deadline == deadline)
            .count(),
        4
    );
    clock.advance(Duration::from_secs(59)).unwrap();
    let next_retry = clock.monotonic_now() + Duration::from_millis(200);
    tokio::select! {
        biased;
        _ = &mut load => panic!("load ended while waiting"),
        _ = &mut check => panic!("check ended while waiting"),
        _ = &mut launch => panic!("create ended while waiting"),
        _ = &mut sync => panic!("sync ended while waiting"),
        () = clock.not_due_check_now(next_retry) => {}
    }
    drop(held);
    clock.advance(Duration::from_millis(200)).unwrap();
    sync.await.unwrap();
    let (checked, launched, loaded) = tokio::join!(check, launch, load);
    checked.unwrap();
    launched.unwrap();

    loaded.unwrap();
    adapter.wait_for_dispatch(&account).await.unwrap();
}
