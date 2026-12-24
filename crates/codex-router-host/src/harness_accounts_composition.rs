#![deny(clippy::wildcard_enum_match_arm)]
use crate::harness_accounts_antigravity_compose::{AntigravityCoordinator, compose_antigravity};
use crate::{AccountExhaustionNoticeBridge, ProviderSessionAccountPinStore};
use antigravity_account_adapter::AntigravityAdapterError;
use claude_account_adapter::{
    ClaudeAccountAdapter, ClaudeAdapterError, ClaudeSessionCoordinator, NativeClaudeCli,
};
use codex_account_adapter::{
    AppServerLifecycleOwner, CodexAccountAdapter, CodexAdapterError, CodexHomeManager,
    CodexLaunchSpec, UnixSocketCodexConnector,
};
use cursor_account_adapter::{
    CursorAccountAdapter, CursorProfileHomeManager, CursorSessionCoordinator, SystemCursorCliPort,
};
use grok_account_adapter::{
    GrokAccountAdapter, GrokProfileHomeManager, GrokSessionCoordinator, SystemGrokCliPort,
};
use router_clock::RuntimeClock;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountPoolStatusSnapshot, AccountProfile, AccountProfileId,
    AccountProfileStorePort, AccountRouterHookPort, AdapterPortError, AuthProbeResult,
    CreditUsagePolicy, DoorEpoch, ExhaustionScope, HarnessAccountAdapter, LaunchMode, PersonId,
    ProfileHomeKind, ProfileQuotaHealth,
};
use switchboard_account_controller::{
    AccountAdapterRegistry, AccountController, ControllerError, ExhaustionDispatch, PoolRequest,
    PrincipalHealth, ReservationGuard, RuntimeStatus, format_human_exhaustion_refusal,
};
use switchboard_account_store::{AccountStore, HARNESS_ACCOUNTS_DATABASE};
use switchboard_credential_custody::{
    CoreDataKeyCustody, CustodyError, CustodyStoreId, DataKeyCreation, HarnessTokenSealer,
    HeldVaultCustodyPort, SecretCustodyBackend,
};
use tokio::sync::Mutex;
use workspace_ids::SessionRef;

type Adapter = CodexAccountAdapter<UnixSocketCodexConnector>;
pub(crate) type ClaudeAdapter = ClaudeAccountAdapter<NativeClaudeCli, HeldVaultCustodyPort>;
pub(crate) type ClaudeCoordinator = ClaudeSessionCoordinator<NativeClaudeCli, HeldVaultCustodyPort>;
type Hooks = Arc<StartupNoticeBridge>;

/// The account runtime is composed before the providers start, but its notices go
/// through delivery routes built after them. Until the bridge is attached, a
/// notice is refused as unavailable.
#[derive(Default)]
pub struct StartupNoticeBridge(
    std::sync::OnceLock<ExhaustionDispatch<AccountExhaustionNoticeBridge>>,
);
impl StartupNoticeBridge {
    pub(crate) fn attach(&self, bridge: AccountExhaustionNoticeBridge) -> std::io::Result<()> {
        self.0
            .set(ExhaustionDispatch::new(bridge.pins.machine.clone(), bridge))
            .map_err(|_| std::io::Error::other("duplicate account notice bridge"))
    }
}
impl AccountRouterHookPort for StartupNoticeBridge {
    async fn emit(
        &self,
        event: switchboard_account_contracts::AccountRouterHookEvent,
    ) -> Result<(), AdapterPortError> {
        self.0
            .get()
            .ok_or(AdapterPortError::Unavailable)?
            .emit(event)
            .await
    }
}
type Launch = (AccountProfileId, CodexLaunchSpec, ReservationGuard);

/// Sealed harness tokens live in their own private directory under the Router root.
const HARNESS_TOKEN_CUSTODY: &str = "harness-token-custody";
const CLAUDE_EXECUTABLE: &str = "claude";

/// The person's own provider homes. The Router never manages, writes or overlaps them.
#[derive(Clone, Debug)]
pub struct HarnessDefaultHomes {
    pub codex: PathBuf,
    pub claude: PathBuf,
    /// `~/.gemini`, also the `--gemini-dir` a managed Antigravity child is given.
    pub gemini: PathBuf,
}

impl HarnessDefaultHomes {
    /// `~/.codex` pairs with `~/.claude` and `~/.gemini`.
    pub fn beside_codex_home(codex_home: &Path) -> std::io::Result<Self> {
        let home = codex_home
            .parent()
            .ok_or_else(|| std::io::Error::other("Codex home has no parent for sibling homes"))?;
        Ok(Self {
            codex: codex_home.to_owned(),
            claude: home.join(".claude"),
            gemini: home.join(".gemini"),
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HarnessAccountsError {
    #[error(transparent)]
    Controller(#[from] ControllerError),
    #[error(transparent)]
    Adapter(#[from] CodexAdapterError),
    #[error(transparent)]
    ClaudeAdapter(#[from] ClaudeAdapterError),
    #[error(transparent)]
    AntigravityAdapter(#[from] AntigravityAdapterError),
    #[error(transparent)]
    Port(#[from] AdapterPortError),
    #[error("{0}")]
    Exhausted(String),
    #[error(transparent)]
    Grok(#[from] grok_account_adapter::GrokAdapterError),
    #[error(transparent)]
    Cursor(#[from] cursor_account_adapter::CursorAdapterError),
}

pub(crate) fn selection_refusal(
    request: &PoolRequest<'_>,
    err: ControllerError,
) -> HarnessAccountsError {
    match &err {
        ControllerError::Selection(reason) => {
            HarnessAccountsError::Exhausted(format_human_exhaustion_refusal(request.scope, reason))
        }
        ControllerError::OutsideScope
        | ControllerError::Stale
        | ControllerError::Pinned(_)
        | ControllerError::Floor(_)
        | ControllerError::Port(_) => err.into(),
    }
}

/// The harness adapters the registry dispatches to.
#[derive(Clone)]
pub struct HostAccountAdapters {
    pub codex: Arc<Adapter>,
    pub codex_lifecycle: Arc<Mutex<AppServerLifecycleOwner>>,
    pub claude: Arc<ClaudeCoordinator>,
    pub antigravity: Arc<AntigravityCoordinator>,
    pub grok: Arc<GrokSessionCoordinator>,
    pub cursor: Arc<CursorSessionCoordinator>,
}

#[derive(Clone)]
pub struct HostAccountAdapterRegistry(HostAccountAdapters);
impl HostAccountAdapterRegistry {
    pub fn new(adapters: HostAccountAdapters) -> Self {
        Self(adapters)
    }
}

/// The executables each harness's sign-in probes run. `None` keeps the harness's
/// default: `claude` from the Host's PATH, and the Grok and Cursor installs
/// under `~/.local/bin`.
#[derive(Debug, Clone, Default)]
pub struct HarnessCliPaths {
    pub claude: Option<PathBuf>,
    pub grok: Option<PathBuf>,
    pub cursor: Option<PathBuf>,
}

fn principal_health(probe: AuthProbeResult) -> PrincipalHealth {
    match probe {
        AuthProbeResult::Authenticated { .. } => PrincipalHealth::Authenticated,
        AuthProbeResult::SignedOut => PrincipalHealth::SignedOut,
        AuthProbeResult::ReauthRequired { .. } => PrincipalHealth::ReauthRequired,
        AuthProbeResult::PrincipalMismatch { .. } => PrincipalHealth::PrincipalMismatch,
        AuthProbeResult::Unavailable => PrincipalHealth::Unavailable,
    }
}

impl AccountAdapterRegistry for HostAccountAdapterRegistry {
    async fn runtime_status(&self, p: &AccountProfile) -> Result<RuntimeStatus, AdapterPortError> {
        if p.home != ProfileHomeKind::ManagedIsolated {
            return Err(AdapterPortError::NotSupported);
        }
        // Liveness and cooldown come from the profile's own door lifecycle.
        let (probe, (runtime_alive, cooldown_until_ms)) = match p.harness {
            AccountHarnessKind::Codex => {
                let door = self
                    .0
                    .codex_lifecycle
                    .lock()
                    .await
                    .door_availability(p.profile_id);
                (
                    self.0.codex.probe_auth(p).await?,
                    (door.serves_new_sessions, door.cooldown_until_ms),
                )
            }
            AccountHarnessKind::Claude => {
                let door = self.0.claude.door_availability(p.profile_id)?;
                (
                    self.0.claude.adapter().probe_auth(p).await?,
                    (door.serves_new_sessions, door.cooldown_until_ms),
                )
            }
            AccountHarnessKind::GrokBuild => (
                self.0.grok.adapter().probe_auth(p).await?,
                self.0.grok.runtime_status(p.profile_id)?,
            ),
            AccountHarnessKind::Cursor => (
                self.0.cursor.adapter().probe_auth(p).await?,
                self.0.cursor.runtime_status(p.profile_id)?,
            ),
            AccountHarnessKind::Antigravity => {
                let probe = self.0.antigravity.adapter().probe_auth(p).await?;
                let door = self.0.antigravity.door_availability(p.profile_id)?;
                (probe, (door.serves_new_sessions, door.cooldown_until_ms))
            }
        };
        Ok(RuntimeStatus {
            principal: principal_health(probe),
            runtime_alive,
            cooldown_until_ms,
        })
    }
    async fn initial_quota(
        &self,
        p: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        if p.home != ProfileHomeKind::ManagedIsolated {
            return Err(AdapterPortError::NotSupported);
        }
        match p.harness {
            AccountHarnessKind::Codex => self.0.codex.probe_quota(p).await,
            AccountHarnessKind::Claude => self.0.claude.adapter().probe_quota(p).await,
            AccountHarnessKind::GrokBuild => self.0.grok.adapter().probe_quota(p).await,
            AccountHarnessKind::Cursor => self.0.cursor.adapter().probe_quota(p).await,
            AccountHarnessKind::Antigravity => self.0.antigravity.adapter().probe_quota(p).await,
        }
    }
}

pub struct HarnessAccountsRuntime<R = HostAccountAdapterRegistry, H = Hooks> {
    pub(crate) grok: Arc<GrokSessionCoordinator>,
    pub(crate) cursor: Arc<CursorSessionCoordinator>,
    controller: AccountController<AccountStore, ProviderSessionAccountPinStore, H, R>,
    pub(crate) pins: ProviderSessionAccountPinStore,
    homes: CodexHomeManager,
    adapter: Arc<Adapter>,
    pub(crate) lifecycle: Arc<Mutex<AppServerLifecycleOwner>>,
    pub(crate) claude: Arc<ClaudeCoordinator>,
    pub(crate) antigravity: Arc<AntigravityCoordinator>,
}

/// Host environment variables a Claude child may inherit, read at the composition root.
pub(crate) fn claude_launch_ambient() -> Vec<(String, String)> {
    claude_account_adapter::filter_launch_allowlist(
        std::env::vars_os().filter_map(|(name, value)| {
            Some((name.into_string().ok()?, value.into_string().ok()?))
        }),
    )
}

/// One harness token store serves every harness: Claude seals its setup tokens
/// under the store's core data key, and Grok and Cursor seal theirs with the
/// token sealer built from that same key.
struct HarnessTokenCustody {
    backend: Arc<dyn SecretCustodyBackend>,
    store: CustodyStoreId,
    sealer: Arc<HarnessTokenSealer>,
}

/// D6: a macOS Host keeps harness tokens in the Keychain; any other Host keeps
/// them in a sealed file store. Test builds always use the sealed file store
/// inside their own temporary root and never reach the login Keychain.
fn open_harness_token_custody(
    root: PathBuf,
    now_ms: i64,
) -> Result<HarnessTokenCustody, CustodyError> {
    #[cfg(all(target_os = "macos", not(any(test, feature = "runtime-test-support"))))]
    let (backend, store) =
        switchboard_credential_custody::open_platform_keychain_custody_for_production(
            root, now_ms,
        )?;
    #[cfg(not(all(target_os = "macos", not(any(test, feature = "runtime-test-support")))))]
    let (backend, store) = {
        let custody = switchboard_credential_custody::SealedFileCustodyBackend::open(root, now_ms)?;
        let store = custody.store_id();
        (Arc::new(custody) as Arc<dyn SecretCustodyBackend>, store)
    };
    let key = CoreDataKeyCustody::new(backend.as_ref(), store).load(DataKeyCreation::MayCreate)?;
    Ok(HarnessTokenCustody {
        backend,
        store,
        sealer: Arc::new(HarnessTokenSealer::from_key(key)),
    })
}

fn compose_claude(
    root: &Path,
    default_claude_home: PathBuf,
    claude_cli: PathBuf,
    clock: Arc<dyn RuntimeClock>,
    custody: &HarnessTokenCustody,
) -> std::io::Result<ClaudeCoordinator> {
    let adapter = ClaudeAdapter::for_router_root(
        root,
        default_claude_home,
        NativeClaudeCli::new(
            claude_cli,
            clock.clone(),
            Duration::from_secs(10),
            claude_launch_ambient(),
        ),
        custody.backend.clone(),
        custody.store,
        HeldVaultCustodyPort,
        clock.clone(),
    )
    .map_err(std::io::Error::other)?;
    Ok(ClaudeCoordinator::new(
        adapter,
        clock,
        Duration::from_secs(1),
    ))
}

impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> HarnessAccountsRuntime<R, H> {
    /// Accounts whose sign-in probes run each harness's default executable.
    pub async fn compose(
        root: &Path,
        default_homes: &HarnessDefaultHomes,
        clock: Arc<dyn RuntimeClock>,
        pins: ProviderSessionAccountPinStore,
        hooks: H,
        registry: impl FnOnce(HostAccountAdapters) -> R,
    ) -> std::io::Result<Self> {
        Self::compose_with_cli_paths(
            root,
            default_homes,
            clock,
            pins,
            hooks,
            registry,
            HarnessCliPaths::default(),
        )
        .await
    }

    /// Accounts whose sign-in probes run the executables the harness workers
    /// themselves run.
    pub async fn compose_with_cli_paths(
        root: &Path,
        default_homes: &HarnessDefaultHomes,
        clock: Arc<dyn RuntimeClock>,
        pins: ProviderSessionAccountPinStore,
        hooks: H,
        registry: impl FnOnce(HostAccountAdapters) -> R,
        cli: HarnessCliPaths,
    ) -> std::io::Result<Self> {
        let default_home = default_homes.codex.as_path();
        let store = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE))
            .await
            .map_err(std::io::Error::other)?;
        let ambient =
            std::env::home_dir().ok_or_else(|| std::io::Error::other("missing ambient home"))?;
        let managed_root = root.canonicalize()?;
        let grok_homes =
            GrokProfileHomeManager::new(&managed_root, &ambient).map_err(std::io::Error::other)?;
        let cursor_homes = CursorProfileHomeManager::new(&managed_root, &ambient)
            .map_err(std::io::Error::other)?;
        let now_ms = clock.utc_now().timestamp_millis();
        let custody_root = managed_root.join(HARNESS_TOKEN_CUSTODY);
        let custody =
            tokio::task::spawn_blocking(move || open_harness_token_custody(custody_root, now_ms))
                .await
                .map_err(std::io::Error::other)?
                .map_err(std::io::Error::other)?;
        let grok = Arc::new(GrokSessionCoordinator::new(
            GrokAccountAdapter::new(
                grok_homes,
                clock.clone(),
                cli.grok.unwrap_or_else(|| ambient.join(".local/bin/grok")),
                SystemGrokCliPort,
                HeldVaultCustodyPort,
                custody.backend.clone(),
                custody.sealer.clone(),
            ),
            Duration::from_secs(1),
        ));
        let cursor = Arc::new(CursorSessionCoordinator::new(
            CursorAccountAdapter::new(
                cursor_homes,
                clock.clone(),
                cli.cursor
                    .unwrap_or_else(|| ambient.join(".local/bin/agent")),
                SystemCursorCliPort,
                HeldVaultCustodyPort,
                custody.backend.clone(),
                custody.sealer.clone(),
            ),
            Duration::from_secs(1),
        ));
        let homes = CodexHomeManager::for_router_root(root, default_home.to_owned())
            .map_err(std::io::Error::other)?;
        let adapter = Arc::new(Adapter::new(
            homes.clone(),
            UnixSocketCodexConnector::new(clock.clone(), Duration::from_secs(10)),
            clock.clone(),
            codex_native_integration::CodexPaths::from_codex_home(default_home.to_owned())
                .managed_executable(),
            false,
            Duration::from_secs(900),
        ));
        let claude = Arc::new(compose_claude(
            root,
            default_homes.claude.clone(),
            cli.claude
                .unwrap_or_else(|| PathBuf::from(CLAUDE_EXECUTABLE)),
            clock.clone(),
            &custody,
        )?);
        let antigravity = Arc::new(compose_antigravity(
            root,
            default_homes.gemini.clone(),
            clock.clone(),
            custody.backend.clone(),
            custody.store,
        )?);
        let lifecycle = Arc::new(Mutex::new(AppServerLifecycleOwner::new(
            clock.clone(),
            Duration::from_secs(1),
        )));
        let controller = AccountController::new(
            clock,
            entropy,
            store,
            pins.clone(),
            hooks,
            registry(HostAccountAdapters {
                codex: adapter.clone(),
                codex_lifecycle: lifecycle.clone(),
                claude: claude.clone(),
                antigravity: antigravity.clone(),
                grok: grok.clone(),
                cursor: cursor.clone(),
            }),
            300_000,
        );
        Ok(Self {
            controller,
            grok,
            cursor,
            pins,
            homes,
            adapter,
            lifecycle,
            claude,
            antigravity,
        })
    }

    /// Only fixtures whose registry releases its adapter copy can replace custody.
    #[cfg(feature = "runtime-test-support")]
    pub fn with_codex_custody_for_test(
        mut self,
        vault: Arc<dyn switchboard_account_contracts::AccountCredentialCustodyPort>,
    ) -> std::io::Result<Self> {
        let adapter = Arc::try_unwrap(self.adapter)
            .map_err(|_| std::io::Error::other("Codex adapter is already shared"))?;
        self.adapter = Arc::new(adapter.with_custody(vault));
        Ok(self)
    }

    #[cfg(feature = "runtime-test-support")]
    pub fn enrolled_machine_for_test(&self) -> &workspace_ids::MachineId {
        &self.pins.machine
    }

    /// The profile a session is durably pinned to, as a test reads it.
    #[cfg(feature = "runtime-test-support")]
    pub async fn pinned_profile_for_test(&self, session: &SessionRef) -> Option<AccountProfileId> {
        use switchboard_account_contracts::SessionPinStorePort;
        self.pins.pinned_profile(session).await.ok().flatten()
    }

    pub fn controller(
        &self,
    ) -> &AccountController<AccountStore, ProviderSessionAccountPinStore, H, R> {
        &self.controller
    }

    pub async fn set_credit_usage_policy(
        &self,
        id: AccountProfileId,
        policy: CreditUsagePolicy,
    ) -> Result<(), ControllerError> {
        self.controller.set_credit_usage_policy(id, policy).await
    }
    pub async fn pool_status_snapshot(
        &self,
        scope: &ExhaustionScope,
        requester: &PersonId,
        limit_id: Option<&str>,
    ) -> Result<AccountPoolStatusSnapshot, ControllerError> {
        self.controller
            .pool_status_snapshot(scope, requester, limit_id)
            .await
    }
    pub async fn select_and_pin_codex_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        previous: Option<AccountProfileId>,
    ) -> Result<Launch, HarnessAccountsError> {
        if request.scope.harness != AccountHarnessKind::Codex {
            return Err(ControllerError::OutsideScope.into());
        }
        let (id, guard) = self
            .controller
            .select_and_pin_new_session(request, session, previous, true)
            .await
            .map_err(|err| selection_refusal(request, err))?;
        let spec = self
            .launch(id, request.requester, session, LaunchMode::Create)
            .await?;
        Ok((id, spec, guard))
    }

    pub async fn restore_pinned_codex_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
    ) -> Result<Launch, HarnessAccountsError> {
        if request.scope.harness != AccountHarnessKind::Codex {
            return Err(ControllerError::OutsideScope.into());
        }
        let (id, guard) = self
            .controller
            .acquire_pinned_session(request, session, true)
            .await?;
        let spec = self
            .launch(
                id,
                request.requester,
                session,
                LaunchMode::RestorePinned {
                    session: session.clone(),
                },
            )
            .await?;
        Ok((id, spec, guard))
    }

    async fn launch(
        &self,
        id: AccountProfileId,
        requester: &PersonId,
        session: &SessionRef,
        mode: LaunchMode,
    ) -> Result<CodexLaunchSpec, HarnessAccountsError> {
        let profile = self
            .controller
            .store()
            .load_profile(id)
            .await?
            .filter(|p| p.home == ProfileHomeKind::ManagedIsolated)
            .ok_or(ControllerError::OutsideScope)?;
        let home = self.homes.prepare_profile_home(&profile)?;
        let epoch = self.lifecycle.lock().await.bind_probed_door(&home)?;
        let spec = self
            .adapter
            .launch_spec_for_requester(&profile, requester, epoch, mode)
            .await?;
        Ok(self
            .lifecycle
            .lock()
            .await
            .bind_session_launch(session, id, spec)?)
    }

    pub async fn acquire_cache_warm_pin(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
    ) -> Result<(AccountProfileId, ReservationGuard), HarnessAccountsError> {
        let (id, guard) = self
            .controller
            .acquire_cache_warm_pin(request, session)
            .await?;
        self.validate_warm_dispatch(session, id).await?;
        Ok((id, guard))
    }

    /// Each harness keeps its own door fence; a warm turn checks the pinned profile's.
    pub(crate) async fn validate_warm_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
    ) -> Result<(), HarnessAccountsError> {
        match self
            .controller
            .store()
            .load_profile(id)
            .await?
            .ok_or(ControllerError::OutsideScope)?
            .harness
        {
            AccountHarnessKind::Codex => self
                .lifecycle
                .lock()
                .await
                .validate_warm_dispatch(session, id)?,
            AccountHarnessKind::Claude => self.claude.validate_warm_dispatch(session, id)?,
            AccountHarnessKind::GrokBuild => self.grok.validate_warm_dispatch(session, id)?,
            AccountHarnessKind::Cursor => self.cursor.validate_warm_dispatch(session, id)?,
            AccountHarnessKind::Antigravity => {
                self.antigravity.validate_warm_dispatch(session, id)?
            }
        }
        Ok(())
    }
    pub async fn on_codex_door_crashed(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), CodexAdapterError> {
        self.lifecycle.lock().await.on_door_crashed(id, epoch)
    }
    pub async fn validate_prompt_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), CodexAdapterError> {
        self.lifecycle
            .lock()
            .await
            .validate_prompt_dispatch(session, id, epoch)
    }
    pub async fn prune_run_rate_observations(
        &self,
        retention_ms: i64,
        limit: u32,
    ) -> Result<u64, ControllerError> {
        self.controller
            .prune_run_rate_observations(retention_ms, limit)
            .await
    }
}

fn entropy() -> Result<[u8; 10], AdapterPortError> {
    let mut bytes = [0; 10];
    getrandom::fill(&mut bytes).map_err(|_| AdapterPortError::Unavailable)?;
    Ok(bytes)
}

pub(crate) async fn compose_host_accounts(
    root: &Path,
    default_home: &Path,
    clock: Arc<dyn RuntimeClock>,
    pins: ProviderSessionAccountPinStore,
    hooks: Hooks,
    cli: HarnessCliPaths,
) -> std::io::Result<Arc<HarnessAccountsRuntime>> {
    HarnessAccountsRuntime::compose_with_cli_paths(
        root,
        &HarnessDefaultHomes::beside_codex_home(default_home)?,
        clock,
        pins,
        hooks,
        HostAccountAdapterRegistry::new,
        cli,
    )
    .await
    .map(Arc::new)
}
