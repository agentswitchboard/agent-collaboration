use super::*;
use crate::{
    AntigravityCliFuture,
    test_fixtures::{api_key_profile, manual_clock, oauth_profile, person, private_root},
};
use switchboard_credential_custody::MemorySecretCustodyBackend;

#[derive(Default)]
pub(crate) struct ScriptedCli {
    pub(crate) signed_in_as: Option<&'static str>,
}
impl AntigravityCliPort for ScriptedCli {
    fn probe_auth_status<'a>(
        &'a self,
        _: &'a Path,
        _: Option<&'a HarnessToken>,
    ) -> AntigravityCliFuture<'a, Option<String>> {
        Box::pin(std::future::ready(Ok(self.signed_in_as.map(str::to_owned))))
    }
    fn probe_quota<'a>(
        &'a self,
        _: &'a Path,
        _: Option<&'a HarnessToken>,
        observed_at_ms: i64,
    ) -> AntigravityCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(std::future::ready(Ok(ProfileQuotaHealth {
            observed_at_ms,
            ..ProfileQuotaHealth::default()
        })))
    }
}

fn adapter() -> (tempfile::TempDir, AntigravityAccountAdapter<ScriptedCli>) {
    let (dir, root, default_gemini) = private_root();
    let adapter = AntigravityAccountAdapter::for_router_root(
        &root,
        default_gemini,
        ScriptedCli::default(),
        Arc::new(MemorySecretCustodyBackend::default()),
        CustodyStoreId::new_v7_from(1, [5; 10]),
        manual_clock(),
    )
    .unwrap();
    (dir, adapter)
}

fn epoch() -> DoorEpoch {
    DoorEpoch::initial().next().unwrap()
}

#[tokio::test]
async fn antigravity_advertises_two_onboarding_methods() {
    let (_dir, adapter) = adapter();
    assert_eq!(
        adapter.onboarding_methods().await.unwrap(),
        [
            OnboardingMethod::BrowserCodePaste,
            OnboardingMethod::NativeApiKey
        ]
    );
    let policy = adapter.policy();
    assert!(policy.supports_quota_telemetry && !policy.supports_device_code_onboarding);
    assert!(policy.supports_extension_projection);
    assert_eq!(adapter.harness_kind(), AccountHarnessKind::Antigravity);
}

#[tokio::test]
async fn create_and_restore_both_require_the_owner_and_use_only_acp_authentication() {
    let (dir, adapter) = adapter();
    let profile = api_key_profile(1);
    let key = HarnessToken::copy_from("AIza-sealed-canary").unwrap();
    adapter.seal_gemini_api_key(&profile, &key).await.unwrap();
    let session = workspace_ids::SessionRef {
        machine_id: String::from(profile.profile_id).parse().unwrap(),
        session_id: "pinned".parse().unwrap(),
    };
    for mode in [LaunchMode::Create, LaunchMode::RestorePinned { session }] {
        assert!(matches!(
            adapter
                .launch_spec(&profile, &person(2), epoch(), mode.clone())
                .await,
            Err(AdapterPortError::NotSupported)
        ));
        let spec = adapter
            .launch_spec(&profile, &person(1), epoch(), mode)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(spec.acp_authenticate_params().unwrap()).unwrap(),
            serde_json::json!({"methodId":"gemini-api-key","_meta":{"apiKey":"AIza-sealed-canary"}})
        );
        assert!(!format!("{spec:?}").contains("canary"));
        let env = spec
            .launch_environment(
                &[("GOOGLE_API_KEY".into(), "foreign".into())],
                &[("GEMINI_API_KEY".into(), "foreign".into())],
            )
            .unwrap();
        assert!(env.is_empty());
    }
    assert!(!crate::test_fixtures::tree_contains(
        dir.path(),
        b"AIza-sealed-canary"
    ));

    assert!(matches!(
        adapter
            .seal_gemini_api_key(&oauth_profile(2, 1), &key)
            .await,
        Err(Error::AuthMethodMismatch)
    ));
    assert!(adapter.delete_gemini_api_key(&profile).await.unwrap());
    assert!(matches!(
        adapter
            .launch_spec(&profile, &person(1), epoch(), LaunchMode::Create)
            .await,
        Err(AdapterPortError::Unavailable)
    ));
    assert_eq!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::SignedOut
    );
    assert!(adapter.probe_quota(&profile).await.is_err());
}

#[tokio::test]
async fn another_person_cannot_prepare_an_oauth_profile_or_read_missing_key_state() {
    let (_dir, adapter) = adapter();
    for profile in [oauth_profile(2, 1), api_key_profile(3)] {
        let home = adapter.homes().home_paths(&profile).unwrap();
        let refused = adapter
            .launch_spec(&profile, &person(2), epoch(), LaunchMode::Create)
            .await;
        assert!(matches!(refused, Err(AdapterPortError::NotSupported)));
        assert!(!home.home.exists());
    }
}

#[tokio::test]
async fn damaged_workspace_does_not_prevent_account_checks_or_sibling_sync() {
    let (dir, adapter) = adapter();
    let root = dir.path().join("router");
    let account = oauth_profile(1, 1);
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
}

#[tokio::test]
async fn check_create_load_and_sync_resume_before_one_minute() {
    use router_clock::RuntimeClock as _;
    use std::time::Duration;
    use switchboard_account_contracts::AccountDirectoryLockPort;
    let clock = manual_clock();
    let (_root, mut adapter) = adapter();
    adapter.clock = clock.clone();
    let account = oauth_profile(1, 1);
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
            switchboard_account_profile_lock::ProfileLocks::observe_contention(
                std::sync::Arc::new(tokio::sync::Notify::new()),
                switchboard_account_contracts::WaitEnd::OneMinute,
                adapter.probe_auth(&account)
            ),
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
}
