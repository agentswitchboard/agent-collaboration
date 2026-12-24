use super::*;
use crate::{
    AntigravityCliFuture,
    test_fixtures::{commercial, manual_clock, person, personal, private_root},
};
use std::sync::Mutex;
use switchboard_account_contracts::{LeaseId, LeaseRenewalHook};
use switchboard_credential_custody::{HeldVaultCustodyPort, MemorySecretCustodyBackend};

/// Records every probe's credential names and answers with a scripted login.
#[derive(Default)]
pub(crate) struct ScriptedCli {
    pub(crate) env_names: Mutex<Vec<Vec<String>>>,
    pub(crate) signed_in_as: Option<&'static str>,
}
impl AntigravityCliPort for ScriptedCli {
    fn probe_auth_status<'a>(
        &'a self,
        _: &'a Path,
        extra_env: &'a [(String, Zeroizing<String>)],
    ) -> AntigravityCliFuture<'a, Option<String>> {
        self.env_names
            .lock()
            .unwrap()
            .push(extra_env.iter().map(|(n, _)| n.clone()).collect());
        Box::pin(std::future::ready(Ok(self.signed_in_as.map(str::to_owned))))
    }
    fn probe_quota<'a>(
        &'a self,
        _: &'a Path,
        _: &'a [(String, Zeroizing<String>)],
        observed_at_ms: i64,
    ) -> AntigravityCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(std::future::ready(Ok(ProfileQuotaHealth {
            observed_at_ms,
            ..ProfileQuotaHealth::default()
        })))
    }
    fn project_extensions<'a>(
        &'a self,
        _: &'a Path,
        _: u64,
        _: &'a str,
    ) -> AntigravityCliFuture<'a, ProjectionReport> {
        Box::pin(std::future::ready(Err(Error::ProjectionUnsupported)))
    }
}

struct NoRenewal;
impl LeaseRenewalHook for NoRenewal {
    fn renew(&self, _: LeaseId) -> CommercialLeaseOutcome {
        CommercialLeaseOutcome::Refused {
            reason: "fixture".to_owned(),
        }
    }
}

type Outcome = Box<dyn Fn() -> CommercialLeaseOutcome + Send + Sync>;
type ErrorCheck = fn(&Error) -> bool;
type DeliveryCase = (
    fn() -> CommercialCredentialDelivery,
    CommercialDeliveryKind,
    &'static [(&'static str, &'static str)],
);
pub(crate) struct ScriptedVault(Outcome);
impl AccountCredentialCustodyPort for ScriptedVault {
    fn acquire_commercial_lease<'a>(
        &'a self,
        _: &'a AccountProfile,
    ) -> switchboard_account_contracts::CommercialLeaseFuture<'a> {
        Box::pin(async move { Ok((self.0)()) })
    }
}

fn lease(expires_at_ms: i64, delivery: fn() -> CommercialCredentialDelivery) -> ScriptedVault {
    ScriptedVault(Box::new(move || CommercialLeaseOutcome::Active {
        lease_id: LeaseId::new_v7(1, [8; 10]),
        delivery: delivery(),
        expires_at_ms,
    }))
}

fn vars(pairs: &[(&str, &str)]) -> Zeroizing<Vec<(String, String)>> {
    Zeroizing::new(
        pairs
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect(),
    )
}

type Fixture<V> = AntigravityAccountAdapter<ScriptedCli, V>;

fn adapter_with<V: AccountCredentialCustodyPort + Send + Sync>(
    vault: V,
    cli: ScriptedCli,
) -> (tempfile::TempDir, Fixture<V>) {
    let (dir, root, default_gemini) = private_root();
    let homes = AntigravityHomeManager::for_router_root(&root, default_gemini).unwrap();
    let adapter = AntigravityAccountAdapter::new(
        homes,
        cli,
        Arc::new(MemorySecretCustodyBackend::default()),
        CustodyStoreId::new_v7_from(1, [5; 10]),
        vault,
        manual_clock(),
    );
    (dir, adapter)
}

fn adapter<V: AccountCredentialCustodyPort + Send + Sync>(
    vault: V,
) -> (tempfile::TempDir, Fixture<V>) {
    adapter_with(vault, ScriptedCli::default())
}

fn epoch() -> DoorEpoch {
    DoorEpoch::initial().next().unwrap()
}

fn now_ms() -> i64 {
    manual_clock().now_ms()
}

#[tokio::test]
async fn onboarding_offers_official_flows_by_credential_class() {
    let (_dir, adapter) = adapter(HeldVaultCustodyPort);
    assert_eq!(
        adapter.onboarding_methods().await.unwrap(),
        vec![
            OnboardingMethod::BrowserCodePaste,
            OnboardingMethod::NativeApiKey,
            OnboardingMethod::CloudVaultLease
        ]
    );
    let ceremony = CeremonyId::new_v7(1, [1; 10]);
    let Ok(OnboardingChallenge::LocalCliInstruction { command_hint }) = adapter
        .begin_onboarding(
            &personal(1, 1),
            ceremony,
            OnboardingMethod::BrowserCodePaste,
        )
        .await
    else {
        panic!("local login instruction")
    };
    let home = adapter.homes.home_paths(&personal(1, 1)).unwrap().home;
    assert_eq!(
        command_hint,
        format!(
            "HOME='{}' AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1 agy login --no-browser",
            home.display()
        )
    );
    let Ok(OnboardingChallenge::LocalCliInstruction { command_hint }) = adapter
        .begin_onboarding(&personal(1, 1), ceremony, OnboardingMethod::NativeApiKey)
        .await
    else {
        panic!("api key instruction")
    };
    assert!(command_hint.contains("GEMINI_API_KEY"), "{command_hint}");
    let Ok(OnboardingChallenge::CloudVaultBind { vault_account_id }) = adapter
        .begin_onboarding(&commercial(2), ceremony, OnboardingMethod::CloudVaultLease)
        .await
    else {
        panic!("vault bind")
    };
    assert_eq!(vault_account_id, String::from(commercial(2).profile_id));
    for (profile, method) in [
        (personal(1, 1), OnboardingMethod::CloudVaultLease),
        (personal(1, 1), OnboardingMethod::DeviceCode),
        (personal(1, 1), OnboardingMethod::SetupToken),
        (commercial(2), OnboardingMethod::BrowserCodePaste),
        (commercial(2), OnboardingMethod::NativeApiKey),
        (commercial(2), OnboardingMethod::SetupToken),
    ] {
        assert!(matches!(
            adapter.begin_onboarding(&profile, ceremony, method).await,
            Err(AdapterPortError::NotSupported)
        ));
    }
    let mut claude = personal(3, 1);
    claude.harness = AccountHarnessKind::Claude;
    assert!(
        adapter
            .begin_onboarding(&claude, ceremony, OnboardingMethod::BrowserCodePaste)
            .await
            .is_err()
    );
    let policy = adapter.policy();
    assert!(policy.supports_quota_telemetry && !policy.supports_device_code_onboarding);
    assert_eq!(adapter.harness_kind(), AccountHarnessKind::Antigravity);
}

#[tokio::test]
async fn oauth_token_extraction_is_refused_for_every_profile() {
    let (_dir, adapter) = adapter(HeldVaultCustodyPort);
    let profile = personal(1, 1);
    let home = adapter.prepare_door(&profile).await.unwrap();
    let token_file = home.app_data_dir.join("oauth_creds.json");
    std::fs::write(&token_file, br#"{"refresh_token":"oauth-refresh-canary"}"#).unwrap();
    let mut wrong_harness = personal(4, 1);
    wrong_harness.harness = AccountHarnessKind::Codex;
    for profile in [personal(1, 1), commercial(2), wrong_harness] {
        assert!(matches!(
            adapter.extract_oauth_tokens_for_proxy(&profile),
            Err(Error::OAuthTokenExtractionForbidden)
        ));
    }
    assert_eq!(
        AdapterPortError::from(Error::OAuthTokenExtractionForbidden),
        AdapterPortError::NotSupported
    );
    let spec = adapter
        .launch_spec_for_requester(&profile, &person(1), epoch(), LaunchMode::Create)
        .await
        .unwrap();
    assert!(
        spec.env_overrides
            .iter()
            .all(|(_, v)| !v.contains("canary"))
    );
    assert!(!format!("{spec:?}").contains("canary"));
    assert_eq!(
        std::fs::read(&token_file).unwrap(),
        br#"{"refresh_token":"oauth-refresh-canary"}"#
    );
}

#[tokio::test]
async fn personal_launches_carry_only_the_owners_sealed_key_on_create_and_restore() {
    let (dir, adapter) = adapter(HeldVaultCustodyPort);
    let owner = person(1);
    let profile = personal(1, 1);
    let login = adapter
        .launch_spec_for_requester(&profile, &owner, epoch(), LaunchMode::Create)
        .await
        .unwrap();
    assert_eq!(
        login.credential_source,
        AntigravityCredentialSource::PersonalOAuthLogin
    );
    assert_eq!(login.override_value(GEMINI_API_KEY_ENV), None);
    assert_eq!(login.override_value(HOME_ENV), login.profile_home.to_str());
    let key = HarnessToken::copy_from("AIza-sealed-canary").unwrap();
    adapter.seal_gemini_api_key(&profile, &key).await.unwrap();
    let sealed = adapter
        .launch_spec_for_requester(&profile, &owner, epoch(), LaunchMode::Create)
        .await
        .unwrap();
    assert_eq!(
        sealed.credential_source,
        AntigravityCredentialSource::PersonalApiKey
    );
    assert_eq!(
        sealed.override_value(GEMINI_API_KEY_ENV),
        Some("AIza-sealed-canary")
    );
    assert!(!format!("{sealed:?}").contains("canary"));
    assert!(!crate::test_fixtures::tree_contains(
        dir.path(),
        b"AIza-sealed-canary"
    ));
    let session = workspace_ids::SessionRef {
        machine_id: String::from(profile.profile_id).parse().unwrap(),
        session_id: "pinned".parse().unwrap(),
    };
    for mode in [
        LaunchMode::Create,
        LaunchMode::RestorePinned {
            session: session.clone(),
        },
    ] {
        assert!(matches!(
            adapter
                .launch_spec_for_requester(&profile, &person(2), epoch(), mode)
                .await,
            Err(Error::PersonalCrossPersonForbidden)
        ));
    }
    assert!(matches!(
        adapter
            .launch_spec(&profile, epoch(), LaunchMode::Create)
            .await,
        Err(AdapterPortError::NotSupported)
    ));
    assert!(matches!(
        adapter.seal_gemini_api_key(&commercial(2), &key).await,
        Err(Error::CredentialClassMismatch)
    ));
    assert!(adapter.delete_gemini_api_key(&profile).await.unwrap());
    let after = adapter
        .launch_spec_for_requester(&profile, &owner, epoch(), LaunchMode::Create)
        .await
        .unwrap();
    assert_eq!(after.override_value(GEMINI_API_KEY_ENV), None);
}

#[tokio::test]
async fn probes_report_oauth_key_and_signed_out_principals() {
    let (_dir, signed_in) = adapter_with(
        HeldVaultCustodyPort,
        ScriptedCli {
            signed_in_as: Some("alice@example.com"),
            ..ScriptedCli::default()
        },
    );
    let profile = personal(1, 1);
    let Ok(AuthProbeResult::Authenticated { auth_mode, .. }) = signed_in.probe_auth(&profile).await
    else {
        panic!("oauth principal")
    };
    assert_eq!(auth_mode, "google-oauth");
    let (_dir, signed_out) = adapter(HeldVaultCustodyPort);
    assert_eq!(
        signed_out.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::SignedOut
    );
    let key = HarnessToken::copy_from("AIza-probe-canary").unwrap();
    signed_out
        .seal_gemini_api_key(&profile, &key)
        .await
        .unwrap();
    let Ok(AuthProbeResult::Authenticated { auth_mode, .. }) =
        signed_out.probe_auth(&profile).await
    else {
        panic!("api key principal")
    };
    assert_eq!(auth_mode, "gemini-api-key");
    assert_eq!(
        signed_out.cli.env_names.lock().unwrap().last().unwrap(),
        &vec![GEMINI_API_KEY_ENV.to_owned()]
    );
    let quota = signed_out.probe_quota(&profile).await.unwrap();
    assert_eq!(quota.observed_at_ms, now_ms());
}

#[tokio::test]
async fn commercial_launches_fail_closed_without_an_unexpired_active_lease() {
    let (_dir, held) = adapter(HeldVaultCustodyPort);
    assert!(matches!(
        held.launch_spec(&commercial(2), epoch(), LaunchMode::Create)
            .await,
        Err(AdapterPortError::Unavailable)
    ));
    assert!(matches!(
        held.launch_spec_for_requester(&commercial(2), &person(9), epoch(), LaunchMode::Create)
            .await,
        Err(Error::VaultSeamUnavailable)
    ));
    assert_eq!(
        held.probe_auth(&commercial(2)).await.unwrap(),
        AuthProbeResult::Unavailable
    );
    assert!(matches!(
        held.probe_quota(&commercial(2)).await,
        Err(AdapterPortError::Unavailable)
    ));
    let outcomes: [(Outcome, ErrorCheck); 3] = [
        (
            Box::new(|| CommercialLeaseOutcome::AwaitingApproval {
                approval_request_id: String::from(LeaseId::new_v7(1, [3; 10])).parse().unwrap(),
            }),
            |e| matches!(e, Error::CommercialLeasePending),
        ),
        (
            Box::new(|| CommercialLeaseOutcome::Renewing {
                lease_id: LeaseId::new_v7(1, [3; 10]),
            }),
            |e| matches!(e, Error::CommercialLeasePending),
        ),
        (
            Box::new(|| CommercialLeaseOutcome::Refused {
                reason: "policy".to_owned(),
            }),
            |e| matches!(e, Error::CommercialLeaseRefused),
        ),
    ];
    for (outcome, expected) in outcomes {
        let (_dir, adapter) = adapter(ScriptedVault(outcome));
        let error = adapter
            .launch_spec_for_requester(&commercial(2), &person(9), epoch(), LaunchMode::Create)
            .await
            .unwrap_err();
        assert!(expected(&error), "{error:?}");
    }
    let direct = || CommercialCredentialDelivery::DirectApiKeyLease {
        env_vars: vars(&[("GEMINI_API_KEY", "expired-canary")]),
    };
    for (expires_at_ms, expired) in [
        (now_ms() - 1, true),
        (now_ms(), true),
        (now_ms() + 1, false),
    ] {
        let (_dir, adapter) = adapter(lease(expires_at_ms, direct));
        let result = adapter
            .launch_spec_for_requester(&commercial(2), &person(9), epoch(), LaunchMode::Create)
            .await;
        if expired {
            assert!(
                matches!(result, Err(Error::CommercialLeaseExpired)),
                "{expires_at_ms}"
            );
        } else {
            result.unwrap();
        }
    }
    for protected in [
        "HOME",
        "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
        "PATH",
        "AGY_EXECUTABLE",
        "lower",
        "1BAD",
        "BAD-NAME",
        "",
    ] {
        let vault = ScriptedVault(Box::new(move || CommercialLeaseOutcome::Active {
            lease_id: LeaseId::new_v7(1, [8; 10]),
            delivery: CommercialCredentialDelivery::ShortLivedCloudStsLease {
                env_vars: vars(&[(protected, "/home/user")]),
                renewal_hook: Box::new(NoRenewal),
            },
            expires_at_ms: now_ms() + 60_000,
        }));
        let (_dir, redirect) = adapter(vault);
        assert!(matches!(
            redirect.probe_auth_status(&commercial(2)).await,
            Err(Error::InvalidLeaseVariable)
        ));
        assert!(matches!(
            redirect
                .launch_spec_for_requester(&commercial(2), &person(9), epoch(), LaunchMode::Create)
                .await,
            Err(Error::InvalidLeaseVariable)
        ));
    }
}

#[tokio::test]
async fn all_three_commercial_deliveries_become_in_memory_overrides() {
    let now = now_ms();
    let cases: [DeliveryCase; 3] = [
        (
            || CommercialCredentialDelivery::GatewayBearerLease {
                endpoint_url: "https://gateway.example.test/gemini".to_owned(),
                bearer_token: Zeroizing::new("gateway-canary".to_owned()),
                renewal_hook: Box::new(NoRenewal),
            },
            CommercialDeliveryKind::GatewayBearer,
            &[
                (
                    "GOOGLE_GEMINI_BASE_URL",
                    "https://gateway.example.test/gemini",
                ),
                ("GEMINI_API_KEY", "gateway-canary"),
            ],
        ),
        (
            || CommercialCredentialDelivery::ShortLivedCloudStsLease {
                env_vars: vars(&[
                    ("GOOGLE_GENAI_USE_VERTEXAI", "true"),
                    (
                        "GOOGLE_APPLICATION_CREDENTIALS",
                        "/run/lease/sts-canary.json",
                    ),
                    ("VERTEX_PROJECT", "fixture-project"),
                ]),
                renewal_hook: Box::new(NoRenewal),
            },
            CommercialDeliveryKind::ShortLivedCloudSts,
            &[
                ("GOOGLE_GENAI_USE_VERTEXAI", "true"),
                (
                    "GOOGLE_APPLICATION_CREDENTIALS",
                    "/run/lease/sts-canary.json",
                ),
                ("VERTEX_PROJECT", "fixture-project"),
            ],
        ),
        (
            || CommercialCredentialDelivery::DirectApiKeyLease {
                env_vars: vars(&[("GEMINI_API_KEY", "direct-canary")]),
            },
            CommercialDeliveryKind::DirectApiKey,
            &[("GEMINI_API_KEY", "direct-canary")],
        ),
    ];
    for (delivery, kind, expected) in cases {
        let (dir, mut adapter) = adapter(lease(now + 60_000, delivery));
        let custody = Arc::new(MemorySecretCustodyBackend::default());
        adapter.custody = custody.clone();
        let spec = adapter
            .launch_spec(&commercial(2), epoch(), LaunchMode::Create)
            .await
            .unwrap();
        let AntigravityCredentialSource::CommercialLease {
            delivery: observed,
            expires_at_ms,
            ..
        } = spec.credential_source.clone()
        else {
            panic!("commercial lease")
        };
        assert_eq!((observed, expires_at_ms), (kind, now + 60_000));
        let environment = spec.launch_environment(&[], &[]).unwrap();
        for (name, value) in expected {
            assert_eq!(spec.override_value(name), Some(*value));
            assert!(environment.contains(&((*name).to_owned(), (*value).to_owned())));
        }
        // The home and file token storage are pinned after every lease variable.
        let tail: Vec<_> = spec
            .env_overrides
            .iter()
            .rev()
            .take(2)
            .map(|(n, _)| n.as_str())
            .collect();
        assert_eq!(tail, [AGY_FORCE_FILE_TOKEN_STORAGE_ENV, HOME_ENV]);
        assert_eq!(spec.override_value(HOME_ENV), spec.profile_home.to_str());
        assert!(!format!("{spec:?}").contains("canary"));
        assert_eq!(custody.account_count(), 0, "no local custody write");
        assert!(!crate::test_fixtures::tree_contains(dir.path(), b"canary"));
    }
}
