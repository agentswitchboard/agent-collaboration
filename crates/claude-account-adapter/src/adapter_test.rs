use super::*;
use crate::{
    ClaudeAuthStatus, ClaudeCliFuture,
    test_fixtures::{commercial, manual_clock, person, personal, private_root},
};
use router_clock::ClockNow as _;
use std::{path::Path, sync::Mutex};
use switchboard_account_contracts::{LeaseId, LeaseRenewalHook};
use switchboard_credential_custody::{HeldVaultCustodyPort, MemorySecretCustodyBackend};

#[derive(Default)]
pub(crate) struct ScriptedCli {
    pub(crate) env_names: Mutex<Vec<Vec<String>>>,
}
impl ClaudeCliPort for ScriptedCli {
    fn probe_auth_status<'a>(
        &'a self,
        config_dir: &'a Path,
        extra_env: &'a [(String, Zeroizing<String>)],
    ) -> ClaudeCliFuture<'a, ClaudeAuthStatus> {
        self.env_names
            .lock()
            .unwrap()
            .push(extra_env.iter().map(|(n, _)| n.clone()).collect());
        let status = ClaudeAuthStatus {
            logged_in: true,
            auth_method: "oauth_token".to_owned(),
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
        _: &'a [(String, Zeroizing<String>)],
    ) -> ClaudeCliFuture<'a, ProfileQuotaHealth> {
        Box::pin(std::future::ready(Ok(ProfileQuotaHealth::default())))
    }
    fn project_extensions<'a>(
        &'a self,
        _: &'a Path,
        _: u64,
        _: &'a str,
    ) -> ClaudeCliFuture<'a, ProjectionReport> {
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

fn adapter<V: AccountCredentialCustodyPort + Send + Sync>(
    vault: V,
) -> (tempfile::TempDir, ClaudeAccountAdapter<ScriptedCli, V>) {
    let (dir, adapter, _) = adapter_with_custody(vault);
    (dir, adapter)
}

fn adapter_with_custody<V: AccountCredentialCustodyPort + Send + Sync>(
    vault: V,
) -> (
    tempfile::TempDir,
    ClaudeAccountAdapter<ScriptedCli, V>,
    Arc<MemorySecretCustodyBackend>,
) {
    let (dir, root, default_home) = private_root();
    let homes = ClaudeHomeManager::for_router_root(&root, default_home).unwrap();
    let custody = Arc::new(MemorySecretCustodyBackend::default());
    let adapter = ClaudeAccountAdapter::new(
        homes,
        ScriptedCli::default(),
        custody.clone(),
        CustodyStoreId::new_v7_from(1, [5; 10]),
        vault,
        manual_clock(),
    );
    (dir, adapter, custody)
}

fn epoch() -> DoorEpoch {
    DoorEpoch::initial().next().unwrap()
}

#[tokio::test]
async fn stalled_reads_keep_their_slots_after_timeout_and_queueing_uses_the_same_budget() {
    use std::{
        pin::pin,
        task::{Context, Poll, Waker},
        time::Duration,
    };
    use tokio::sync::oneshot;

    let (_dir, mut adapter) = adapter(HeldVaultCustodyPort);
    let clock = manual_clock();
    adapter.clock = clock.clone();
    let mut context = Context::from_waker(Waker::noop());
    let mut stalled = Vec::new();
    for _ in 0..2 {
        let (entered, started) = oneshot::channel();
        let (release, resume) = oneshot::channel();
        let mut read = pin!(adapter.custody_read(move |_, _| {
            let _ = entered.send(());
            let _ = resume.blocking_recv();
            Ok(())
        }));
        assert!(read.as_mut().poll(&mut context).is_pending());
        started.await.unwrap();
        stalled.push(release);
        clock.advance(Duration::from_secs(5)).unwrap();
        assert!(matches!(
            read.as_mut().poll(&mut context),
            Poll::Ready(Err(Error::KeychainTimedOut))
        ));
    }
    assert_eq!(adapter.read_slots.available_permits(), 0);
    for _ in 0..3 {
        let (entered, mut started) = oneshot::channel();
        let mut queued = pin!(adapter.custody_read(move |_, _| {
            let _ = entered.send(());
            Ok(())
        }));
        assert!(queued.as_mut().poll(&mut context).is_pending());
        clock.advance(Duration::from_millis(4_999)).unwrap();
        assert!(queued.as_mut().poll(&mut context).is_pending());
        clock.advance(Duration::from_millis(1)).unwrap();
        assert!(matches!(
            queued.as_mut().poll(&mut context),
            Poll::Ready(Err(Error::KeychainTimedOut))
        ));
        assert_eq!(
            started.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
    }
    for release in stalled {
        release.send(()).unwrap();
    }
    adapter.custody_read(|_, _| Ok(())).await.unwrap();
}

#[tokio::test]
async fn onboarding_offers_official_flows_by_credential_class() {
    let (_dir, adapter) = adapter(HeldVaultCustodyPort);
    assert_eq!(
        adapter.onboarding_methods().await.unwrap(),
        vec![
            OnboardingMethod::SetupToken,
            OnboardingMethod::BrowserCodePaste,
            OnboardingMethod::CloudVaultLease
        ]
    );
    let ceremony = CeremonyId::new_v7(1, [1; 10]);
    let setup: &[&str] = &["claude setup-token"];
    let login: &[&str] = &[
        "claude auth login --claudeai",
        "claude auth login --console",
    ];
    for (method, expected) in [
        (OnboardingMethod::SetupToken, setup),
        (OnboardingMethod::BrowserCodePaste, login),
    ] {
        let Ok(OnboardingChallenge::LocalCliInstruction { command_hint }) = adapter
            .begin_onboarding(&personal(1, 1), ceremony, method)
            .await
        else {
            panic!("local instruction")
        };
        assert!(
            command_hint.starts_with("CLAUDE_CONFIG_DIR='"),
            "{command_hint}"
        );
        for command in expected {
            assert!(command_hint.contains(command), "{command_hint}");
        }
        // Every command in the hint runs inside the profile's own directory.
        let directory = command_hint.split_whitespace().next().unwrap();
        assert_eq!(
            command_hint.matches("CLAUDE_CONFIG_DIR=").count(),
            command_hint.matches(directory).count()
        );
        assert_eq!(
            command_hint.matches("CLAUDE_CONFIG_DIR=").count(),
            expected.len()
        );
        assert!(!command_hint.contains("--bare"));
    }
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
        (commercial(2), OnboardingMethod::SetupToken),
        (commercial(2), OnboardingMethod::BrowserCodePaste),
        (commercial(2), OnboardingMethod::NativeApiKey),
    ] {
        assert!(matches!(
            adapter.begin_onboarding(&profile, ceremony, method).await,
            Err(AdapterPortError::NotSupported)
        ));
    }
    let mut codex = personal(3, 1);
    codex.harness = AccountHarnessKind::Codex;
    assert!(
        adapter
            .begin_onboarding(&codex, ceremony, OnboardingMethod::SetupToken)
            .await
            .is_err()
    );
    let policy = adapter.policy();
    assert!(policy.supports_quota_telemetry && !policy.supports_device_code_onboarding);
}

#[tokio::test]
async fn personal_launches_carry_only_the_owners_sealed_token() {
    let (_dir, adapter) = adapter(HeldVaultCustodyPort);
    let owner = person(1);
    let profile = personal(1, 1);
    let login = adapter
        .launch_spec_for_requester(&profile, &owner, epoch(), LaunchMode::Create)
        .await
        .unwrap();
    assert_eq!(
        login.credential_source,
        ClaudeCredentialSource::PersonalLogin
    );
    assert_eq!(login.override_value(CLAUDE_CODE_OAUTH_TOKEN_ENV), None);
    let token = HarnessToken::copy_from("sk-ant-oat-canary").unwrap();
    adapter.seal_setup_token(&profile, &token).await.unwrap();
    let sealed = adapter
        .launch_spec_for_requester(&profile, &owner, epoch(), LaunchMode::Create)
        .await
        .unwrap();
    assert_eq!(
        sealed.credential_source,
        ClaudeCredentialSource::PersonalSetupToken
    );
    assert_eq!(
        sealed.override_value(CLAUDE_CODE_OAUTH_TOKEN_ENV),
        Some("sk-ant-oat-canary")
    );
    assert_eq!(
        sealed.override_value("CLAUDE_CONFIG_DIR"),
        sealed.config_dir.to_str()
    );
    assert!(matches!(
        adapter
            .launch_spec_for_requester(&profile, &person(2), epoch(), LaunchMode::Create)
            .await,
        Err(Error::CrossPersonForbidden)
    ));
    assert!(matches!(
        adapter
            .launch_spec(&profile, epoch(), LaunchMode::Create)
            .await,
        Err(AdapterPortError::NotSupported)
    ));
    assert!(matches!(
        adapter.seal_setup_token(&commercial(2), &token).await,
        Err(Error::CredentialClassMismatch)
    ));
    let probe = adapter.probe_auth(&profile).await.unwrap();
    assert!(matches!(probe, AuthProbeResult::Authenticated { .. }));
    assert_eq!(
        adapter.cli.env_names.lock().unwrap().last().unwrap(),
        &vec![CLAUDE_CODE_OAUTH_TOKEN_ENV.to_owned()]
    );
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
    let now = manual_clock().utc_now().timestamp_millis();
    let (_dir, expired) = adapter(lease(now, || {
        CommercialCredentialDelivery::DirectApiKeyLease {
            env_vars: vars(&[("ANTHROPIC_API_KEY", "expired-canary")]),
        }
    }));
    assert!(matches!(
        expired
            .launch_spec_for_requester(&commercial(2), &person(9), epoch(), LaunchMode::Create)
            .await,
        Err(Error::CommercialLeaseExpired)
    ));
    let (_dir, redirect) = adapter(lease(now + 1, || {
        CommercialCredentialDelivery::DirectApiKeyLease {
            env_vars: vars(&[("CLAUDE_CONFIG_DIR", "/home/user/.claude")]),
        }
    }));
    assert!(matches!(
        redirect
            .launch_spec_for_requester(&commercial(2), &person(9), epoch(), LaunchMode::Create)
            .await,
        Err(Error::InvalidLeaseVariable)
    ));
}

#[tokio::test]
async fn all_three_commercial_deliveries_become_in_memory_overrides() {
    let now = manual_clock().utc_now().timestamp_millis();
    let cases: [DeliveryCase; 3] = [
        (
            || CommercialCredentialDelivery::GatewayBearerLease {
                endpoint_url: "https://gateway.example.test/anthropic".to_owned(),
                bearer_token: Zeroizing::new("gateway-canary".to_owned()),
                renewal_hook: Box::new(NoRenewal),
            },
            CommercialDeliveryKind::GatewayBearer,
            &[
                (
                    "ANTHROPIC_BASE_URL",
                    "https://gateway.example.test/anthropic",
                ),
                ("ANTHROPIC_AUTH_TOKEN", "gateway-canary"),
            ],
        ),
        (
            || CommercialCredentialDelivery::ShortLivedCloudStsLease {
                env_vars: vars(&[
                    ("CLAUDE_CODE_USE_BEDROCK", "1"),
                    ("AWS_SESSION_TOKEN", "sts-canary"),
                ]),
                renewal_hook: Box::new(NoRenewal),
            },
            CommercialDeliveryKind::ShortLivedCloudSts,
            &[
                ("CLAUDE_CODE_USE_BEDROCK", "1"),
                ("AWS_SESSION_TOKEN", "sts-canary"),
            ],
        ),
        (
            || CommercialCredentialDelivery::DirectApiKeyLease {
                env_vars: vars(&[("ANTHROPIC_API_KEY", "direct-canary")]),
            },
            CommercialDeliveryKind::DirectApiKey,
            &[("ANTHROPIC_API_KEY", "direct-canary")],
        ),
    ];
    for (delivery, kind, expected) in cases {
        let (dir, adapter, custody) = adapter_with_custody(lease(now + 60_000, delivery));
        let spec = adapter
            .launch_spec(&commercial(2), epoch(), LaunchMode::Create)
            .await
            .unwrap();
        let ClaudeCredentialSource::CommercialLease {
            delivery: observed,
            expires_at_ms,
            ..
        } = spec.credential_source.clone()
        else {
            panic!("commercial lease")
        };
        assert_eq!((observed, expires_at_ms), (kind, now + 60_000));
        for (name, value) in expected {
            assert_eq!(spec.override_value(name), Some(*value));
        }
        assert_eq!(
            spec.override_value("CLAUDE_CONFIG_DIR"),
            spec.config_dir.to_str()
        );
        assert!(!format!("{spec:?}").contains("canary"));
        assert_eq!(custody.account_count(), 0, "no local custody write");
        assert!(!crate::test_fixtures::tree_contains(dir.path(), b"canary"));
    }
}

/// An active lease is usable strictly before its expiry instant and never at it.
#[tokio::test]
async fn a_lease_expiring_at_the_current_instant_fails_closed() {
    let now = manual_clock().utc_now().timestamp_millis();
    let direct = || CommercialCredentialDelivery::DirectApiKeyLease {
        env_vars: vars(&[("ANTHROPIC_API_KEY", "boundary-canary")]),
    };
    for (expires_at_ms, usable) in [(now - 1, false), (now, false), (now + 1, true)] {
        let (dir, adapter) = adapter(lease(expires_at_ms, direct));
        let launch = adapter
            .launch_spec_for_requester(&commercial(2), &person(9), epoch(), LaunchMode::Create)
            .await;
        if usable {
            assert_eq!(
                launch.unwrap().override_value("ANTHROPIC_API_KEY"),
                Some("boundary-canary")
            );
        } else {
            assert!(
                matches!(launch, Err(Error::CommercialLeaseExpired)),
                "expires_at {expires_at_ms} now {now}"
            );
            assert!(!crate::test_fixtures::tree_contains(
                dir.path(),
                b"boundary-canary"
            ));
        }
    }
}

/// A commercial lease that names `HOME` is refused like one that names the
/// isolated directory: the lease never relocates the profile.
#[tokio::test]
async fn a_lease_that_moves_home_is_refused() {
    let now = manual_clock().utc_now().timestamp_millis();
    for name in [
        "HOME",
        "CLAUDE_CONFIG_DIR",
        "PATH",
        "CLAUDE_CODE_EXECUTABLE",
    ] {
        let (_dir, adapter) = adapter(ScriptedVault(Box::new(move || {
            CommercialLeaseOutcome::Active {
                lease_id: LeaseId::new_v7(1, [8; 10]),
                delivery: CommercialCredentialDelivery::DirectApiKeyLease {
                    env_vars: vars(&[("ANTHROPIC_API_KEY", "k"), (name, "/home/user")]),
                },
                expires_at_ms: now + 60_000,
            }
        })));
        assert!(
            matches!(
                adapter
                    .launch_spec_for_requester(
                        &commercial(2),
                        &person(9),
                        epoch(),
                        LaunchMode::Create
                    )
                    .await,
                Err(Error::InvalidLeaseVariable)
            ),
            "{name}"
        );
    }
}

/// Sign-in probing consumes a lease exactly as a launch does: a lease naming the
/// isolated directory or a Host-controlled variable is refused before the CLI runs.
#[tokio::test]
async fn auth_probes_refuse_a_lease_that_redirects_a_protected_variable() {
    let now = manual_clock().utc_now().timestamp_millis();
    for name in [
        "CLAUDE_CONFIG_DIR",
        "HOME",
        "PATH",
        "CLAUDE_CODE_EXECUTABLE",
    ] {
        let (_dir, adapter) = adapter(ScriptedVault(Box::new(move || {
            CommercialLeaseOutcome::Active {
                lease_id: LeaseId::new_v7(1, [8; 10]),
                delivery: CommercialCredentialDelivery::DirectApiKeyLease {
                    env_vars: vars(&[("ANTHROPIC_API_KEY", "k"), (name, "/home/user")]),
                },
                expires_at_ms: now + 60_000,
            }
        })));
        assert!(
            matches!(
                adapter.probe_auth_status(&commercial(2)).await,
                Err(Error::InvalidLeaseVariable)
            ),
            "{name}"
        );
        assert!(
            adapter.cli.env_names.lock().unwrap().is_empty(),
            "{name}: the CLI ran"
        );
    }
}
