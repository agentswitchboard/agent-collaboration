//! Profile launch contracts use real adapters and lifecycle owners with fixture credentials.
//! The controller case uses simulated health and quota, except for Codex quota wire mapping.
//! Cursor and Grok remain adapter-only here. Neither case starts a managed Host provider.
use super::*;
use AccountHarnessKind as Harness;
use AccountRouterHookEvent as Event;
use HarnessAuthMethod as Auth;
use ProfileIneligibilityReason as Reason;
use switchboard_credential_custody::{
    CoreDataKeyCustody, DataKeyCreation, HarnessToken, HarnessTokenSealer, SealedFileCustodyBackend,
};

mod adapter_launches;

const CANARY: &str = "profile-credential-canary";
const BACKOFF: Duration = Duration::from_millis(1);

struct Matrix {
    f: Fixture,
    custody: Arc<SealedFileCustodyBackend>,
    session: SessionRef,
}

impl Matrix {
    async fn new(harness: Harness) -> Self {
        let mut f = Fixture::new().await;
        f.scope.harness = harness;
        f.root = f.root.canonicalize().unwrap();
        let custody =
            Arc::new(SealedFileCustodyBackend::open(f.root.join("custody"), 100).unwrap());
        let session = SessionRef {
            machine_id: f.scope.machine_id.clone(),
            session_id: "conformance".parse().unwrap(),
        };
        Self {
            f,
            custody,
            session,
        }
    }

    fn profile(&self, auth_method: Auth) -> AccountProfile {
        let id = match auth_method {
            Auth::OAuth => 3,
            Auth::ApiKey => 4,
            Auth::SetupToken => 5,
        };
        AccountProfile {
            auth_method,
            ..self.f.profile(id)
        }
    }

    async fn check_policy(&self, adapter: &impl HarnessAccountAdapter) {
        use OnboardingMethod::{BrowserCodePaste, DeviceCode, NativeApiKey, SetupToken};
        let harness = self.f.scope.harness;
        assert_eq!(adapter.harness_kind(), harness);
        let primary = matches!(
            harness,
            Harness::Codex | Harness::Claude | Harness::Antigravity
        );
        assert_eq!(
            adapter.policy(),
            ProviderPolicyDescriptor {
                supports_quota_telemetry: primary,
                supports_device_code_onboarding: matches!(
                    harness,
                    Harness::Codex | Harness::GrokBuild
                ),
                supports_extension_projection: primary,
            }
        );
        let methods = adapter.onboarding_methods().await.unwrap();
        let expected: &[OnboardingMethod] = match harness {
            Harness::Codex => &[DeviceCode, NativeApiKey],
            Harness::Claude => &[BrowserCodePaste, SetupToken, NativeApiKey],
            Harness::Antigravity => &[BrowserCodePaste, NativeApiKey],
            Harness::Cursor => &[BrowserCodePaste],
            Harness::GrokBuild => &[DeviceCode],
        };
        assert_eq!(methods.len(), expected.len());
        assert!(expected.iter().all(|method| methods.contains(method)));
    }

    fn modes(&self) -> [LaunchMode; 2] {
        [
            LaunchMode::Create,
            LaunchMode::RestorePinned {
                session: self.session.clone(),
            },
        ]
    }

    async fn owner_launch<A: HarnessAccountAdapter>(
        &self,
        adapter: &A,
        profile: &AccountProfile,
        epoch: DoorEpoch,
        mode: &LaunchMode,
    ) -> A::LaunchSpec {
        let other = String::from(key(7)).parse().unwrap();
        assert!(matches!(
            adapter
                .launch_spec(profile, &other, epoch, mode.clone())
                .await,
            Err(AdapterPortError::NotSupported)
        ));
        adapter
            .launch_spec(profile, &self.f.owner, epoch, mode.clone())
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn phase_one_codex_launch_preserves_file_auth_on_create_and_restore() {
    Matrix::new(Harness::Codex).await.codex().await;
}

#[tokio::test]
async fn phase_one_claude_launch_uses_only_the_selected_auth_method() {
    Matrix::new(Harness::Claude).await.claude().await;
}

#[tokio::test]
async fn phase_one_antigravity_launch_keeps_api_keys_in_acp_authentication() {
    Matrix::new(Harness::Antigravity).await.antigravity().await;
}

#[tokio::test]
async fn deferred_cursor_adapter_checks_the_owner_and_fences_crashed_sessions() {
    Matrix::new(Harness::Cursor).await.cursor().await;
}

#[tokio::test]
async fn deferred_grok_adapter_checks_the_owner_and_fences_crashed_sessions() {
    Matrix::new(Harness::GrokBuild).await.grok().await;
}

#[tokio::test]
async fn v6_controller_policy_restores_pins_across_all_harnesses() {
    for harness in [
        Harness::Codex,
        Harness::Claude,
        Harness::Antigravity,
        Harness::GrokBuild,
        Harness::Cursor,
    ] {
        let mut f = Fixture::new().await;
        f.scope.harness = harness;
        let req = f.request(&[]);
        let current = f.record("active", None).await;
        let hooks = Arc::new(Events::default());
        let runtime = f.runtime(hooks.clone()).await;
        let ctrl = runtime.controller();
        ctrl.store().save_profile(&f.profile(3)).await.unwrap();
        let (id, active) = ctrl
            .select_and_pin_new_session(&req, &current, None, true)
            .await
            .unwrap();
        let mut outside = f.profile(5);
        outside.harness = if harness == Harness::Claude {
            Harness::Codex
        } else {
            Harness::Claude
        };
        ctrl.store().save_profile(&outside).await.unwrap();
        let mut foreign_profile = f.profile(6);
        foreign_profile.owner_person_id = String::from(key(9)).parse().unwrap();
        ctrl.store().save_profile(&foreign_profile).await.unwrap();
        let reading = if harness == Harness::Codex {
            super::legacy_failure_modes::codex_limits(
                serde_json::json!({"hasCredits":true,"balance":"58395","unlimited":false}),
                QuotaUpdateKind::AuthoritativeFull,
            )
        } else {
            let mut simulated = quota(100);
            simulated.credits_availability = Some(CreditsSummary::Unlimited);
            simulated
                .windows
                .insert(0, QuotaWindow::from_minutes(300, 12, Some(200)).unwrap());
            simulated
        };
        let deadline = if harness == Harness::Codex {
            432_000_000
        } else {
            200_100
        };
        ctrl.observe_quota(&req, id, reading, QuotaUpdateKind::AuthoritativeFull, false)
            .await
            .unwrap();
        let before = ctrl.load_snapshot_for(id).unwrap();
        let probes = f.registry.0.lock().unwrap().clone();
        let foreign = String::from(key(9)).parse().unwrap();
        assert!(matches!(
            runtime.pool_status_snapshot(&f.scope, &foreign, None).await,
            Err(ControllerError::OutsideScope)
        ));
        let status = runtime
            .pool_status_snapshot(&f.scope, &f.owner, None)
            .await
            .unwrap();
        let [visible] = status.profiles.as_slice() else {
            panic!("expected exactly one visible profile")
        };
        assert_eq!(visible.profile_id, id);
        assert_eq!(visible.owner_person_id, f.owner);
        assert_eq!(visible.auth_method, Auth::OAuth);
        assert_eq!(
            status.pool.exhaustion_episode_state_tag,
            ExhaustionEpisodeStateTag::Exhausted
        );
        assert_eq!(
            (
                status.pool.usable_count,
                status.pool.blocked_count,
                status.pool.blocked_with_credits_count
            ),
            (0, 1, 1)
        );
        assert_eq!(status.pool.earliest_reset_at_ms, Some(deadline));
        assert_eq!(
            status.pool.time_until_earliest_reset_ms,
            Some(deadline - 100)
        );
        assert_eq!(
            status.pool.reasons,
            [ProfileStatusReason {
                profile_id: id,
                reason: Reason::CreditsBlockedByPolicy
            }]
        );
        assert_eq!(ctrl.load_snapshot_for(id).unwrap(), before);
        assert_eq!(hooks.0.lock().unwrap().len(), 1);
        assert_eq!(*f.registry.0.lock().unwrap(), probes);
        let other = f.record("new", None).await;
        assert!(matches!(
            ctrl.select_and_pin_new_session(&req, &other, Some(id), true)
                .await,
            Err(ControllerError::Selection(_))
        ));
        assert_eq!(f.pins.pinned_profile(&other).await.unwrap(), None);
        let mut api_key_sibling = f.profile(4);
        api_key_sibling.auth_method = Auth::ApiKey;
        ctrl.store().save_profile(&api_key_sibling).await.unwrap();
        let (sibling, load) = ctrl
            .select_and_pin_new_session(&req, &other, Some(id), true)
            .await
            .unwrap();
        assert_eq!(sibling, key(4));
        assert!(hooks.0.lock().unwrap().iter().any(|event| matches!(
            event,
            Event::AccountFailoverTriggered {
                harness: kind,
                from_profile_id,
                to_profile_id,
                reason: Reason::CreditsBlockedByPolicy,
                ..
            } if *kind == harness && *from_profile_id == id && *to_profile_id == sibling
        )));
        assert!(!f.registry.0.lock().unwrap().contains(&outside.profile_id));
        assert!(
            !f.registry
                .0
                .lock()
                .unwrap()
                .contains(&foreign_profile.profile_id)
        );
        drop((active, load, runtime));
        let restarted = f.runtime(Events::default()).await;
        let (restored, _guard) = restarted
            .controller()
            .acquire_pinned_session(&req, &current, true)
            .await
            .unwrap();
        assert_eq!(restored, id);
        assert_eq!(f.pins.pinned_profile(&current).await.unwrap(), Some(id));
    }
}
