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
async fn onboarding_accepts_only_the_profiles_auth_method() {
    let (_dir, adapter) = adapter();
    let ceremony = CeremonyId::new_v7(1, [1; 10]);
    let methods = adapter.onboarding_methods().await.unwrap();
    assert_eq!(
        methods,
        [
            OnboardingMethod::SetupToken,
            OnboardingMethod::BrowserCodePaste,
            OnboardingMethod::NativeApiKey
        ]
    );
    let mut foreign = personal(4, 1);
    foreign.harness = AccountHarnessKind::Codex;
    for (profile, expected, commands) in [
        (
            setup_profile(),
            OnboardingMethod::SetupToken,
            &["claude setup-token"][..],
        ),
        (
            personal(1, 1),
            OnboardingMethod::BrowserCodePaste,
            &[
                "claude auth login --claudeai",
                "claude auth login --console",
            ][..],
        ),
        (
            api_key_profile(3),
            OnboardingMethod::NativeApiKey,
            &["Anthropic API key"][..],
        ),
    ] {
        for method in methods
            .iter()
            .copied()
            .chain([OnboardingMethod::DeviceCode])
        {
            assert!(matches!(
                adapter.begin_onboarding(&foreign, ceremony, method).await,
                Err(AdapterPortError::NotSupported)
            ));
            let result = adapter.begin_onboarding(&profile, ceremony, method).await;
            if method != expected {
                assert!(matches!(result, Err(AdapterPortError::NotSupported)));
                continue;
            }
            let Ok(OnboardingChallenge::LocalCliInstruction { command_hint }) = result else {
                panic!("local instruction")
            };
            for command in commands {
                assert!(command_hint.contains(command), "{command_hint}");
            }
            if method != OnboardingMethod::NativeApiKey {
                let config = adapter.prepare_door(&profile).await.unwrap().config_dir;
                assert_eq!(
                    command_hint
                        .matches(&format!("CLAUDE_CONFIG_DIR='{}'", config.display()))
                        .count(),
                    commands.len()
                );
                assert!(!command_hint.contains("--bare"));
            }
        }
    }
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
