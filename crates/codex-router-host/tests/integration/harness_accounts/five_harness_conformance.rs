//! Switchboard V6 and V7. Only the Codex quota fixture passes through a vendor wire mapper.
use super::*;
use AccountHarnessKind as Harness;
use AccountRouterHookEvent as Event;
use ProfileIneligibilityReason as Reason;
use std::sync::atomic::{AtomicBool, Ordering};
use switchboard_credential_custody::{
    CoreDataKeyCustody, DataKeyCreation, HarnessTokenSealer, SealedFileCustodyBackend,
};
use zeroize::Zeroizing;

mod adapter_launches;

const GATEWAY: &str = "https://gateway.example.test/v1";
const CANARY: &str = "switchboard-lease-canary";
const BACKOFF: Duration = Duration::from_millis(1);

#[derive(Clone, Copy)]
enum Delivery {
    Held,
    Gateway(&'static str, &'static str),
    Sts(&'static str),
    Direct(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    Held,
    Invalid,
    LaunchExpired,
    ConfirmationExpired,
}

struct RenewalProbe(Arc<AtomicBool>);
impl LeaseRenewalHook for RenewalProbe {
    fn renew(&self, _: LeaseId) -> CommercialLeaseOutcome {
        self.0.store(true, Ordering::Relaxed);
        CommercialLeaseOutcome::Refused {
            reason: "Switchboard launch must not renew".into(),
        }
    }
}

// Active cases supply only the port response. Held cases use Switchboard's actual held port.
struct VaultInput {
    delivery: Delivery,
    expires: i64,
    renewal_attempted: Arc<AtomicBool>,
}
impl AccountCredentialCustodyPort for VaultInput {
    fn acquire_commercial_lease<'a>(&'a self, p: &'a AccountProfile) -> CommercialLeaseFuture<'a> {
        Box::pin(async move {
            assert!(matches!(
                p.credential,
                CredentialClass::OrgCommercial { .. }
            ));
            let vars = |key: &str| Zeroizing::new(vec![(key.to_owned(), CANARY.to_owned())]);
            let delivery = match self.delivery {
                Delivery::Held => return HeldVaultCustodyPort.acquire_commercial_lease(p).await,
                Delivery::Gateway(url, bearer) => {
                    CommercialCredentialDelivery::GatewayBearerLease {
                        endpoint_url: url.into(),
                        bearer_token: Zeroizing::new(bearer.into()),
                        renewal_hook: Box::new(RenewalProbe(self.renewal_attempted.clone())),
                    }
                }
                Delivery::Sts(name) => CommercialCredentialDelivery::ShortLivedCloudStsLease {
                    env_vars: vars(name),
                    renewal_hook: Box::new(RenewalProbe(self.renewal_attempted.clone())),
                },
                Delivery::Direct(name) => CommercialCredentialDelivery::DirectApiKeyLease {
                    env_vars: vars(name),
                },
            };
            Ok(CommercialLeaseOutcome::Active {
                lease_id: LeaseId::new_v7(1, [8; 10]),
                delivery,
                expires_at_ms: self.expires,
            })
        })
    }
}

pub(super) fn active_codex_vault() -> Arc<dyn AccountCredentialCustodyPort> {
    Arc::new(VaultInput {
        delivery: Delivery::Direct("OPENAI_API_KEY"),
        expires: 1_000,
        renewal_attempted: Arc::default(),
    })
}

struct Matrix {
    f: Fixture,
    custody: Arc<SealedFileCustodyBackend>,
    sealer: Arc<HarnessTokenSealer>,
    profile: AccountProfile,
    session: SessionRef,
}
impl Matrix {
    async fn new(harness: Harness) -> Self {
        let mut f = Fixture::new().await;
        f.scope.harness = harness;
        f.root = f.root.canonicalize().unwrap();
        let custody =
            Arc::new(SealedFileCustodyBackend::open(f.root.join("custody"), 100).unwrap());
        let key_material = CoreDataKeyCustody::new(custody.as_ref(), custody.store_id())
            .load(DataKeyCreation::MayCreate)
            .unwrap();
        let mut profile = f.profile(3);
        profile.credential = CredentialClass::OrgCommercial {
            organization_id: "fixture".into(),
            workspace_id: String::from(key(6)).parse().unwrap(),
        };
        let session = SessionRef {
            machine_id: f.scope.machine_id.clone(),
            session_id: "conformance".parse().unwrap(),
        };
        Self {
            f,
            custody,
            sealer: Arc::new(HarnessTokenSealer::from_key(key_material)),
            profile,
            session,
        }
    }

    fn check_policy(&self, adapter: &impl HarnessAccountAdapter) {
        let h = self.profile.harness;
        assert_eq!(adapter.harness_kind(), h);
        assert_eq!(
            adapter.policy(),
            ProviderPolicyDescriptor {
                supports_quota_telemetry: matches!(
                    h,
                    Harness::Codex | Harness::Claude | Harness::Antigravity
                ),
                supports_device_code_onboarding: matches!(h, Harness::Codex | Harness::GrokBuild),
                supports_extension_projection: false,
            }
        );
    }

    fn personal_cases(&self) -> [(AccountProfile, PersonId); 2] {
        let mut default = self.f.profile(4);
        default.home = ProfileHomeKind::DefaultHome;
        [
            (default, self.f.owner.clone()),
            (self.f.profile(5), String::from(key(7)).parse().unwrap()),
        ]
    }

    fn keys(&self) -> (&'static str, &'static str, &'static str) {
        match self.profile.harness {
            Harness::Codex => ("OPENAI_BASE_URL", "OPENAI_API_KEY", "OPENAI_API_KEY"),
            Harness::Claude => (
                "ANTHROPIC_BASE_URL",
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_API_KEY",
            ),
            Harness::Antigravity => ("GOOGLE_GEMINI_BASE_URL", "GEMINI_API_KEY", "GEMINI_API_KEY"),
            Harness::Cursor => ("CURSOR_API_ENDPOINT", "CURSOR_API_KEY", "CURSOR_API_KEY"),
            Harness::GrokBuild => ("XAI_BASE_URL", "XAI_API_KEY", "XAI_API_KEY"),
        }
    }
    fn check_environment(
        &self,
        delivery: Delivery,
        debug: &str,
        entries: Vec<(String, String)>,
        mut expected: Vec<(String, String)>,
    ) {
        assert!(!debug.contains(CANARY) && !debug.contains(GATEWAY));
        let (url, bearer, key) = self.keys();
        assert!(
            !matches!(delivery, Delivery::Held),
            "held vault supplied credentials"
        );
        match delivery {
            Delivery::Held => {}
            Delivery::Gateway(..) => {
                expected.extend([(url.into(), GATEWAY.into()), (bearer.into(), CANARY.into())])
            }
            Delivery::Sts(_) => expected.push(("AWS_SESSION_TOKEN".into(), CANARY.into())),
            Delivery::Direct(_) => expected.push((key.into(), CANARY.into())),
        }
        let mut actual = entries;
        actual.sort();
        expected.sort();
        assert!(
            actual == expected,
            "Switchboard launch environment mismatch for {:?}",
            self.profile.harness
        );
    }

    async fn check(
        &self,
        delivery: Delivery,
        expires: i64,
        delay: u64,
        expected: Result<(), Refusal>,
    ) {
        let renewal_attempted = Arc::new(AtomicBool::new(false));
        let input = VaultInput {
            delivery,
            expires,
            renewal_attempted: renewal_attempted.clone(),
        };
        let clock = clock();
        let result = match self.profile.harness {
            Harness::Codex => self.codex(input, clock, delay).await,
            Harness::Claude => self.claude(input, clock, delay).await,
            Harness::Antigravity => self.antigravity(input, clock, delay).await,
            Harness::GrokBuild => self.grok(input, clock, delay).await,
            Harness::Cursor => self.cursor(input, clock, delay).await,
        };
        assert!(
            !renewal_attempted.load(Ordering::Relaxed),
            "Switchboard launch must not renew"
        );
        assert_eq!(
            result, expected,
            "{:?} expiry {expires} delay {delay}",
            self.profile.harness
        );
    }
}

async fn real_adapter_matrix(harness: Harness) {
    let matrix = Matrix::new(harness).await;
    matrix
        .check(Delivery::Held, 101, 0, Err(Refusal::Held))
        .await;
    matrix
        .check(Delivery::Direct(matrix.keys().2), 1000, 0, Ok(()))
        .await;
    for url in [
        "http://gateway.example.test",
        "https://u:p@gateway.example.test",
        "https://gateway.example.test?q",
        "https://gateway.example.test#fragment",
        "https:///missing",
    ] {
        matrix
            .check(
                Delivery::Gateway(url, CANARY),
                101,
                0,
                Err(Refusal::Invalid),
            )
            .await;
    }
    matrix
        .check(
            Delivery::Gateway(GATEWAY, "  "),
            101,
            0,
            Err(Refusal::Invalid),
        )
        .await;
    for name in [
        "DYLD_INSERT_LIBRARIES",
        "ld_preload",
        "NODE_OPTIONS",
        "BASH_ENV",
        "ENV",
        "ZDOTDIR",
        "PYTHONPATH",
        "Home",
        "pAtH",
        "TMPDIR",
        "CLAUDE_CONFIG_DIR",
        "CLAUDE_CODE_EXECUTABLE",
        "CODEX_HOME",
        "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
        "CURSOR_CONFIG",
        "GROK_HOME",
        "SSL_CERT_FILE",
        "http_proxy",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
    ] {
        for invalid in [Delivery::Direct(name), Delivery::Sts(name)] {
            matrix.check(invalid, 101, 0, Err(Refusal::Invalid)).await;
        }
    }
    for delivery in [
        Delivery::Gateway(GATEWAY, CANARY),
        Delivery::Sts("AWS_SESSION_TOKEN"),
        Delivery::Direct(matrix.keys().2),
    ] {
        for (expires, delay, expected) in [
            (101, 0, Ok(())),
            (100, 0, Err(Refusal::LaunchExpired)),
            (99, 0, Err(Refusal::LaunchExpired)),
            (101, 1, Err(Refusal::ConfirmationExpired)),
            (101, 2, Err(Refusal::ConfirmationExpired)),
        ] {
            matrix.check(delivery, expires, delay, expected).await;
        }
    }
}

#[tokio::test]
async fn v6_v7_codex() {
    real_adapter_matrix(Harness::Codex).await;
}
#[tokio::test]
async fn v6_v7_claude() {
    real_adapter_matrix(Harness::Claude).await;
}
#[tokio::test]
async fn v6_v7_antigravity() {
    real_adapter_matrix(Harness::Antigravity).await;
}
#[tokio::test]
async fn v6_v7_cursor() {
    real_adapter_matrix(Harness::Cursor).await;
}
#[tokio::test]
async fn v6_v7_grok() {
    real_adapter_matrix(Harness::GrokBuild).await;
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
        assert_eq!(status.profiles.len(), 1);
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
        ctrl.store().save_profile(&f.profile(4)).await.unwrap();
        let (sibling, load) = ctrl
            .select_and_pin_new_session(&req, &other, Some(id), true)
            .await
            .unwrap();
        assert_eq!(sibling, key(4));
        assert!(hooks.0.lock().unwrap().iter().any(|event|matches!(event,Event::AccountFailoverTriggered{harness:kind,from_profile_id,to_profile_id,reason:Reason::CreditsBlockedByPolicy,..} if *kind==harness && *from_profile_id==id && *to_profile_id==sibling)));
        assert!(!f.registry.0.lock().unwrap().contains(&outside.profile_id));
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
