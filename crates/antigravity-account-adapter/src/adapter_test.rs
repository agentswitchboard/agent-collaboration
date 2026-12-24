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
async fn onboarding_requires_the_profiles_auth_method_and_isolates_login() {
    let (_dir, adapter) = adapter();
    assert_eq!(
        adapter.onboarding_methods().await.unwrap(),
        [
            OnboardingMethod::BrowserCodePaste,
            OnboardingMethod::NativeApiKey
        ]
    );
    let ceremony = CeremonyId::new_v7(1, [1; 10]);
    let oauth = oauth_profile(1, 1);
    let key_profile = api_key_profile(2);
    let Ok(OnboardingChallenge::LocalCliInstruction { command_hint }) = adapter
        .begin_onboarding(&oauth, ceremony, OnboardingMethod::BrowserCodePaste)
        .await
    else {
        panic!("local login instruction")
    };
    let dir = adapter.homes.home_paths(&oauth).unwrap().gemini_dir;
    assert!(command_hint.ends_with(&format!(
        "AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1 agy login --no-browser --gemini-dir '{}' --app-data-dir app-data",
        dir.display()
    )));
    assert!(command_hint.contains("-u GOOGLE_API_KEY"));
    assert!(!command_hint.contains(" HOME="));
    let Ok(OnboardingChallenge::LocalCliInstruction { command_hint }) = adapter
        .begin_onboarding(&key_profile, ceremony, OnboardingMethod::NativeApiKey)
        .await
    else {
        panic!("api key instruction")
    };
    assert!(command_hint.contains(&String::from(key_profile.profile_id)));
    for (profile, method) in [
        (&oauth, OnboardingMethod::NativeApiKey),
        (&oauth, OnboardingMethod::DeviceCode),
        (&oauth, OnboardingMethod::SetupToken),
        (&key_profile, OnboardingMethod::BrowserCodePaste),
        (&key_profile, OnboardingMethod::SetupToken),
    ] {
        assert!(matches!(
            adapter.begin_onboarding(profile, ceremony, method).await,
            Err(AdapterPortError::NotSupported)
        ));
    }
    let mut claude = oauth_profile(3, 1);
    claude.harness = AccountHarnessKind::Claude;
    assert!(
        adapter
            .begin_onboarding(&claude, ceremony, OnboardingMethod::BrowserCodePaste)
            .await
            .is_err()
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
