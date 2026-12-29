//! Drive mock account histories through provider commands and observe their receipts.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A history must fail directly on an unexpected admission or observation."
)]

use super::cache_warm_expectations::{MACHINE, identity};
use super::cache_warm_fixture::{CacheWarmFixture, ObservedOwner, ProviderFrame};
use super::cache_warm_harness::Cli;
use super::cache_warm_harness::ConnectMockAcp;
use codex_router_antigravity_pool::{AntigravityAccountPool, profile_lock::lock_file};
use codex_router_state::antigravity_accounts::{
    AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome, EnrolledPrincipal,
    ReauthResult, new_identity,
};
use codex_router_state::{provider_proxy_database_path, sqlite::AsyncSqliteStateStore};
use collaboration_contracts::{ProviderConversationBackend, SettingsTransportAuthority};
use collaboration_protocol::{
    ConversationCloseRequest, ConversationCreateRequest, ConversationLoadRequest,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, ConversationPromptRequest, EndpointRef, MessageDelivery,
    OperationId, ProviderIdentity, ProviderRequestedPolicy, ProviderRequestedSettings,
    ProviderSettingName, ProviderSettingsSetRequest, ProviderWorkingDirectory, RouterAccess,
    SessionId, SessionRef,
};
use collaboration_runtime::provider_cache_warm::{
    ResolvedSessionWarmPolicy, WARM_PROMPT_TEXT, WarmHarness, WarmPolicyLookup,
    WarmPolicyResolveFuture, WarmPolicyResolver, WarmRun, WarmSessionScope,
};
use provider_session_machines::{
    cache_warm_policy::PolicyWarmCadence, session_setting_machine::SettingValueId,
};
use router_clock::{ManualClock, RuntimeClock};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex, atomic::Ordering},
    time::Duration,
};
use switchboard_coordination_ports::keep_warm_tools::{HarnessKind, KeepWarmScopeWire};
use switchboard_message_system::keep_warm_tool_port::KeepWarmChangeNotice;
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;
use tokio::sync::{Mutex, mpsc, oneshot};
use uuid::Uuid;

pub const EVERY: Duration = Duration::from_secs(25 * 60);
pub const OPUS: &str = "claude-opus";

struct Policy {
    disabled: StdMutex<HashSet<String>>,
    blocked_model: StdMutex<Option<String>>,
    called: mpsc::UnboundedSender<String>,
}
impl WarmPolicyResolver for Policy {
    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        _: WarmHarness,
        model: Option<SettingValueId>,
    ) -> WarmPolicyResolveFuture<'a> {
        Box::pin(async move {
            let id = String::from(target.session_id);
            let enabled = !self
                .disabled
                .lock()
                .expect("disabled sessions")
                .contains(&id)
                && !self
                    .blocked_model
                    .lock()
                    .expect("disabled model")
                    .as_ref()
                    .is_some_and(|blocked| model.as_ref().is_some_and(|model| model.0 == *blocked));
            let _ended = self.called.send(id.clone());
            WarmPolicyLookup::Resolved(ResolvedSessionWarmPolicy {
                cadence: enabled.then_some(PolicyWarmCadence {
                    every: EVERY,
                    keep_warm_for: Duration::from_secs(3600 * 4),
                }),
                scope: Some(WarmSessionScope {
                    organization_id: "mock-org".into(),
                    workspace_id: "mock-workspace".into(),
                    machine_id: MACHINE.into(),
                    central_session_id: id,
                }),
            })
        })
    }
}

pub struct CacheWarmHistory {
    pub host: CacheWarmFixture,
    pub root: PathBuf,
    pub clock: Arc<ManualClock>,
    pub pool: Arc<AntigravityAccountPool>,
    cli: Arc<Cli>,
    state: AsyncSqliteStateStore,
    pub endpoint: EndpointRef,
    pub accounts: Vec<Uuid>,
    targets: Vec<SessionRef>,
    pub pins: HashMap<SessionRef, Uuid>,
    pub(super) warm_frames: Vec<String>,
    policy: Arc<Policy>,
    pub lookups: mpsc::UnboundedReceiver<String>,
    pub owners: mpsc::UnboundedReceiver<ObservedOwner>,
}

impl CacheWarmHistory {
    pub(crate) async fn new(
        warm: Arc<dyn super::WarmFixturePorts>,
        root: PathBuf,
        count: usize,
        last_boot_retired: bool,
        pinned_count: usize,
        connect: ConnectMockAcp,
    ) -> Self {
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let state = AsyncSqliteStateStore::open(&provider_proxy_database_path(&root))
            .await
            .expect("account store");
        let mut accounts = Vec::new();
        for index in 0..count {
            let name = format!("profile-{index}");
            let profile = root.join(&name);
            std::fs::create_dir(&profile).expect("profile home");
            let id = AntigravityAccountId::new(clock.utc_now()).expect("account ID");
            state
                .register_antigravity_account(
                    id,
                    &AntigravityAccountLabel::parse(&name).expect("profile label"),
                    &AntigravityProfileHome::parse(&profile).expect("profile home"),
                    &EnrolledPrincipal::from_status(&name).expect("principal"),
                    clock.utc_now(),
                )
                .await
                .expect("enrollment");
            accounts.push(id.uuid());
        }
        let cli = Arc::new(Cli::default());
        let pool = AntigravityAccountPool::open(root.clone(), clock.clone(), cli.clone())
            .await
            .expect("account pool");
        let (called, lookups) = mpsc::unbounded_channel();
        let policy = Arc::new(Policy {
            disabled: StdMutex::default(),
            blocked_model: StdMutex::default(),
            called,
        });
        let identity = identity();
        let endpoint = identity.endpoint.clone();
        let store = Arc::new(Mutex::new(
            ProviderOperationStore::open(&root.join("operations.sqlite"))
                .await
                .expect("operations"),
        ));
        let mut pins = HashMap::new();
        let mut targets = Vec::new();
        let mut boot = Vec::new();
        for (index, &id) in accounts.iter().enumerate() {
            let auth = AntigravityAccountId::try_from(id).expect("account ID");
            let revision = state
                .read_auth_fence(auth)
                .await
                .expect("auth fence")
                .revision;
            boot.push((id, revision, !(last_boot_retired && index == count - 1)));
            if index >= pinned_count {
                continue;
            }
            let target = SessionRef {
                endpoint: endpoint.clone(),
                session_id: SessionId::try_from(Uuid::now_v7().to_string()).expect("session ID"),
            };
            store
                .lock()
                .await
                .record_session(&ProviderSessionRecord {
                    account_profile_id: None,
                    desired_state: Default::default(),
                    target: target.clone(),
                    antigravity_account_id: Some(id),
                    working_directory: cwd(&root),
                    requested_policy: requested_policy(),
                    created_by: actor(),
                    approver: actor(),
                    updated_at_ms: 0,
                    resume: Default::default(),
                })
                .await
                .expect("record pinned session before Host start");
            pins.insert(target.clone(), id);
            targets.push(target);
        }
        let host = CacheWarmFixture::start(
            warm,
            identity,
            pool.clone(),
            &boot,
            store,
            clock.clone(),
            policy.clone(),
            connect,
        )
        .await
        .expect("start mock provider supervisor");
        let owners = host.observe_owners();
        Self {
            host,
            root,
            clock,
            pool,
            cli,
            state,
            endpoint,
            accounts,
            targets,
            pins,
            warm_frames: Vec::new(),
            policy,
            lookups,
            owners,
        }
    }

    pub fn target(&self, index: usize) -> SessionRef {
        self.targets.get(index).expect("fixture target").clone()
    }

    pub async fn load(&mut self, target: &SessionRef) -> WarmRun {
        let operation = OperationId::generate();
        self.host
            .supervisor
            .load(ConversationLoadRequest {
                operation_id: operation.clone(),
                target: target.clone(),
                generation: None,
                working_directory: cwd(&self.root),
                requested_by: actor(),
                approver: actor(),
                requested_policy: requested_policy(),
            })
            .await
            .expect("load admitted");
        assert!(matches!(
            self.settled(operation).await,
            ConversationOperationSettlement::Loaded { .. }
        ));
        assert!(
            self.pins
                .get(target)
                .and_then(|&account| self.host.owner_observer_count(account))
                .is_some_and(|count| count >= 2),
            "I1/I2: both observers attached to the active door"
        );
        let live = self
            .host
            .supervisor
            .owner_session_snapshot_for_test(target)
            .expect("live owner")
            .owner;
        let observation = self
            .owner_when(target, |observation| {
                observation.snapshot.owner == live
                    && CacheWarmFixture::live_run(observation).is_some()
            })
            .await;
        assert_eq!(
            Some(self.pool.pin(&sid(target)).expect("session pin")),
            self.pins.get(target).copied()
        );
        assert!(
            self.host
                .models
                .model_for_local_session(&sid(target))
                .is_some(),
            "I1/I2 ledger after load"
        );
        CacheWarmFixture::live_run(&observation).expect("live run")
    }

    pub async fn prompt(&mut self, target: &SessionRef, hold: bool) -> OperationId {
        let operation = OperationId::generate();
        let text = if hold { "hold busy turn" } else { "real turn" };
        self.host
            .supervisor
            .prompt(ConversationPromptRequest {
                operation_id: operation.clone(),
                input_id: None,
                target: target.clone(),
                generation: None,
                requested_by: actor(),
                approver: actor(),
                prompt: serde_json::from_value(serde_json::json!({"kind":"humanUser","text":text}))
                    .expect("prompt"),
                delivery: MessageDelivery::Auto,
            })
            .await
            .expect("prompt admitted");
        self.frame_for(target, text).await;
        if !hold {
            assert!(matches!(
                self.settled(operation.clone()).await,
                ConversationOperationSettlement::PromptCompleted { .. }
            ));
        }
        operation
    }

    pub async fn settled(&self, operation_id: OperationId) -> ConversationOperationSettlement {
        let outcome = self
            .host
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id,
                timeout_seconds: 3600.try_into().expect("operation budget"),
            })
            .await
            .expect("operation settled successfully");
        let ConversationOperationWaitOutput::Available { settlement } = outcome.output else {
            panic!("operation did not settle");
        };
        settlement
    }

    pub async fn owner_when(
        &mut self,
        target: &SessionRef,
        matches: impl Fn(&ObservedOwner) -> bool,
    ) -> ObservedOwner {
        loop {
            let seen = self.owners.recv().await.expect("owner observer");
            if seen.session == sid(target) && matches(&seen) {
                return seen;
            }
        }
    }

    async fn frame_for(&mut self, target: &SessionRef, text: &str) {
        loop {
            let frame = self
                .host
                .provider_frames
                .recv()
                .await
                .expect("provider evidence");
            self.check_frame(&frame);
            if frame.session == sid(target) && frame.text.as_deref() == Some(text) {
                return;
            }
        }
    }

    pub fn check_frame(&mut self, frame: &ProviderFrame) {
        if frame.text.as_deref() == Some(WARM_PROMPT_TEXT) {
            self.warm_frames.push(frame.session.clone());
        }
        let observed = SessionRef {
            endpoint: self.endpoint.clone(),
            session_id: SessionId::try_from(frame.session.clone()).expect("provider session ID"),
        };
        assert_eq!(
            self.pins.get(&observed),
            Some(&frame.account),
            "I8: {frame:?}"
        );
    }

    pub async fn prime(&mut self, target: &SessionRef) {
        self.clock
            .advance(Duration::from_millis(1))
            .expect("stagger warm deadline");
        self.prompt(target, false).await;
        self.clock
            .not_due_check_now(
                self.clock.monotonic_now().after(EVERY.min(
                    provider_session_machines::cache_warm_policy::REMOTE_POLICY_POLL_INTERVAL,
                )),
            )
            .await;
    }

    pub async fn await_warm(&mut self, target: &SessionRef) {
        self.frame_for(target, WARM_PROMPT_TEXT).await;
        loop {
            let (session, accepted) = self
                .host
                .warm_completions
                .recv()
                .await
                .expect("warm submission receipt");
            if &session == target {
                assert!(accepted, "warm submission for {target:?}");
                break;
            }
        }
        self.host.supervisor.drain_fixture_operation_tasks().await;
    }

    pub async fn warm(&mut self, target: &SessionRef) {
        self.prime(target).await;
        self.clock
            .advance(EVERY + Duration::from_secs(1))
            .expect("warm interval");
        self.await_warm(target).await;
    }

    pub async fn reauth(&self, account: Uuid) {
        let writer = lock_file(&self.root, account).expect("profile lock file");
        // A timer can already hold the shared lease before operation admission.
        // Wait on the lock itself, leaving the executor free to settle that turn.
        let _exclusive = tokio::task::spawn_blocking(move || {
            writer.lock().expect("reauth exclusive profile lock");
            writer
        })
        .await
        .expect("profile writer");
        let account = AntigravityAccountId::try_from(account).expect("account ID");
        let now = self.clock.utc_now();
        let attempt = new_identity(now).expect("reauth attempt");
        self.state
            .begin_reauth(account, attempt, false, now)
            .await
            .expect("begin reauth");
        self.state
            .finish_reauth(account, attempt, ReauthResult::Valid, now)
            .await
            .expect("finish reauth");
    }

    pub async fn exit(&mut self, account: Uuid) {
        while self.host.child_stopped.try_recv().is_ok() {}
        self.host.on_exit(account);
        assert_eq!(self.host.child_stopped.recv().await, Some(account));
        assert!(self.pool.runtime_retired(account));
        for (target, pinned) in &self.pins {
            if *pinned == account {
                assert!(
                    self.host
                        .models
                        .model_for_local_session(&sid(target))
                        .is_none(),
                    "I5: exited owner left model"
                );
            }
        }
    }

    pub fn policy_notice(&self) {
        self.host.policy_changed(&KeepWarmChangeNotice {
            scope: KeepWarmScopeWire::Machine {
                id: MACHINE.parse().expect("machine ID"),
            },
            harness: HarnessKind::Antigravity,
        });
    }

    pub fn status_count(&self) -> usize {
        self.cli.status_checks.load(Ordering::SeqCst)
    }

    /// Holds the next account check until the test sends the received release.
    pub fn pause_next_account_check(&self) -> oneshot::Receiver<oneshot::Sender<()>> {
        let (reached, arrived) = oneshot::channel();
        assert!(
            self.cli
                .pause_status
                .lock()
                .expect("status pause")
                .replace(reached)
                .is_none()
        );
        arrived
    }

    pub fn disable_session(&self, target: &SessionRef, disabled: bool) {
        let mut sessions = self.policy.disabled.lock().expect("disabled sessions");
        if disabled {
            sessions.insert(sid(target));
        } else {
            sessions.remove(&sid(target));
        }
        drop(sessions);
        self.policy_notice();
    }

    pub fn disable_opus(&self) {
        *self.policy.blocked_model.lock().expect("blocked model") = Some(OPUS.to_owned());
        self.policy_notice();
    }

    pub async fn set_model(&mut self, target: &SessionRef, value: &str) {
        self.host
            .supervisor
            .settings_set_with_transport(
                ProviderSettingsSetRequest {
                    target: target.clone(),
                    actor: actor(),
                    setting: ProviderSettingName::Model,
                    full_access_approval_id: None,
                    value: value.to_owned(),
                },
                SettingsTransportAuthority::OwnerSocket,
            )
            .await
            .expect("model applied");
        self.owner_when(target, |observation| {
            collaboration_runtime::provider_cache_warm::confirmed_session_model(
                &observation.snapshot.settings,
            )
            .is_some_and(|model| model.0 == value)
        })
        .await;
        assert_eq!(
            self.host.models.model_for_local_session(&sid(target)),
            Some(SettingValueId(value.to_owned()))
        );
    }

    pub fn create_request(&self) -> ConversationCreateRequest {
        ConversationCreateRequest {
            session_kind: None,
            operation_id: OperationId::generate(),
            endpoint: self.endpoint.clone(),
            generation: None,
            working_directory: cwd(&self.root),
            created_by: actor(),
            approver: actor(),
            requested_policy: requested_policy(),
            work_roots: Vec::new(),
            settings: Some(ProviderRequestedSettings {
                mode: Some("auto".into()),
                ..Default::default()
            }),
            target_machine_id: None,
            full_access_approval_id: None,
        }
    }

    pub async fn create(&mut self) -> SessionRef {
        let request = self.create_request();
        let operation = request.operation_id.clone();
        self.host
            .supervisor
            .create(request)
            .await
            .expect("create admitted");
        let ConversationOperationSettlement::Created { target, .. } = self.settled(operation).await
        else {
            panic!("create did not settle");
        };
        self.pins.insert(
            target.clone(),
            self.pool.pin(&sid(&target)).expect("new session pin"),
        );
        assert_eq!(self.host.requested_mode(&target).as_deref(), Some("auto"));
        target
    }

    pub async fn close(&self, target: &SessionRef) {
        let operation = OperationId::generate();
        self.host
            .supervisor
            .close(ConversationCloseRequest {
                operation_id: operation.clone(),
                target: target.clone(),
                generation: None,
                requested_by: actor(),
                approver: actor(),
            })
            .await
            .expect("close admitted");
        assert!(matches!(
            self.settled(operation).await,
            ConversationOperationSettlement::Closed { .. }
        ));
    }
}

pub fn sid(target: &SessionRef) -> String {
    String::from(target.session_id.clone())
}
fn cwd(path: &Path) -> ProviderWorkingDirectory {
    path.display().to_string().try_into().expect("cwd")
}
pub(crate) fn actor() -> ProviderIdentity {
    serde_json::from_value(serde_json::json!({"humanId":"mock-owner"})).expect("owner")
}
fn requested_policy() -> ProviderRequestedPolicy {
    ProviderRequestedPolicy {
        access: RouterAccess::WriteRestricted,
    }
}
