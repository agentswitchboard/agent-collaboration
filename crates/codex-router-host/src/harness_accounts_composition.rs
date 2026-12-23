#![deny(clippy::wildcard_enum_match_arm)]
use crate::{AccountExhaustionNoticeBridge, ProviderSessionAccountPinStore};
use claude_account_adapter::{
    ClaudeAccountAdapter, ClaudeAdapterError, ClaudeSessionCoordinator, NativeClaudeCli,
};
use codex_account_adapter::{
    AppServerLifecycleOwner, CodexAccountAdapter, CodexAdapterError, CodexHomeManager,
    CodexLaunchSpec, UnixSocketCodexConnector,
};
use router_clock::RuntimeClock;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookPort, AdapterPortError, AuthProbeResult, DoorEpoch, HarnessAccountAdapter,
    LaunchMode, ProfileHomeKind, ProfileQuotaHealth,
};
use switchboard_account_controller::{
    AccountAdapterRegistry, AccountController, ControllerError, ExhaustionDispatch, PoolRequest,
    PrincipalHealth, ReservationGuard, RuntimeStatus, format_human_exhaustion_refusal,
};
use switchboard_account_store::{AccountStore, HARNESS_ACCOUNTS_DATABASE};
use switchboard_credential_custody::{
    CustodyError, CustodyStoreId, HeldVaultCustodyPort, SecretCustodyBackend,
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

/// Sealed setup tokens live in their own private directory under the Router root.
const HARNESS_TOKEN_CUSTODY: &str = "harness-token-custody";
const CLAUDE_EXECUTABLE: &str = "claude";

#[derive(Debug, thiserror::Error)]
pub enum HarnessAccountsError {
    #[error(transparent)]
    Controller(#[from] ControllerError),
    #[error(transparent)]
    Adapter(#[from] CodexAdapterError),
    #[error(transparent)]
    ClaudeAdapter(#[from] ClaudeAdapterError),
    #[error(transparent)]
    Port(#[from] AdapterPortError),
    #[error("{0}")]
    Exhausted(String),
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
}

#[derive(Clone)]
pub struct HostAccountAdapterRegistry(HostAccountAdapters);
impl HostAccountAdapterRegistry {
    pub fn new(adapters: HostAccountAdapters) -> Self {
        Self(adapters)
    }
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
        let (probe, door) = match p.harness {
            AccountHarnessKind::Codex => (
                self.0.codex.probe_auth(p).await?,
                self.0
                    .codex_lifecycle
                    .lock()
                    .await
                    .door_availability(p.profile_id),
            ),
            AccountHarnessKind::Claude => (
                self.0.claude.adapter().probe_auth(p).await?,
                self.0.claude.door_availability(p.profile_id)?,
            ),
            AccountHarnessKind::Antigravity
            | AccountHarnessKind::GrokBuild
            | AccountHarnessKind::Cursor => return Err(AdapterPortError::NotSupported),
        };
        Ok(RuntimeStatus {
            principal: principal_health(probe),
            runtime_alive: door.serves_new_sessions,
            cooldown_until_ms: door.cooldown_until_ms,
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
            AccountHarnessKind::Antigravity
            | AccountHarnessKind::GrokBuild
            | AccountHarnessKind::Cursor => Err(AdapterPortError::NotSupported),
        }
    }
}

pub struct HarnessAccountsRuntime<R = HostAccountAdapterRegistry, H = Hooks> {
    controller: AccountController<AccountStore, ProviderSessionAccountPinStore, H, R>,
    pub(crate) pins: ProviderSessionAccountPinStore,
    homes: CodexHomeManager,
    adapter: Arc<Adapter>,
    pub(crate) lifecycle: Arc<Mutex<AppServerLifecycleOwner>>,
    pub(crate) claude: Arc<ClaudeCoordinator>,
}

/// Host environment variables a Claude child may inherit, read at the composition root.
pub(crate) fn claude_launch_ambient() -> Vec<(String, String)> {
    claude_account_adapter::filter_launch_allowlist(
        std::env::vars_os().filter_map(|(name, value)| {
            Some((name.into_string().ok()?, value.into_string().ok()?))
        }),
    )
}

type OpenedCustody = (Arc<dyn SecretCustodyBackend>, CustodyStoreId);

/// D6: a macOS Host keeps harness tokens in the Keychain; any other Host keeps
/// them in a sealed file store. Test builds always use the sealed file store
/// inside their own temporary root and never reach the login Keychain.
fn open_harness_token_custody(root: PathBuf, now_ms: i64) -> Result<OpenedCustody, CustodyError> {
    #[cfg(all(target_os = "macos", not(any(test, feature = "runtime-test-support"))))]
    {
        switchboard_credential_custody::open_platform_keychain_custody_for_production(root, now_ms)
    }
    #[cfg(not(all(target_os = "macos", not(any(test, feature = "runtime-test-support")))))]
    {
        let custody = switchboard_credential_custody::SealedFileCustodyBackend::open(root, now_ms)?;
        let store = custody.store_id();
        Ok((Arc::new(custody), store))
    }
}

async fn compose_claude(
    root: &Path,
    default_claude_home: PathBuf,
    claude_cli: PathBuf,
    clock: Arc<dyn RuntimeClock>,
) -> std::io::Result<ClaudeCoordinator> {
    let custody_root = root.join(HARNESS_TOKEN_CUSTODY);
    let now_ms = clock.utc_now().timestamp_millis();
    let (custody, store) =
        tokio::task::spawn_blocking(move || open_harness_token_custody(custody_root, now_ms))
            .await
            .map_err(std::io::Error::other)?
            .map_err(std::io::Error::other)?;
    let adapter = ClaudeAdapter::for_router_root(
        root,
        default_claude_home,
        NativeClaudeCli::new(
            claude_cli,
            clock.clone(),
            Duration::from_secs(10),
            claude_launch_ambient(),
        ),
        custody,
        store,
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
    /// Accounts whose Claude sign-in probes run `claude` from the Host's PATH.
    pub async fn compose(
        root: &Path,
        default_home: &Path,
        default_claude_home: &Path,
        clock: Arc<dyn RuntimeClock>,
        pins: ProviderSessionAccountPinStore,
        hooks: H,
        registry: impl FnOnce(HostAccountAdapters) -> R,
    ) -> std::io::Result<Self> {
        Self::compose_with_claude_cli(
            root,
            default_home,
            default_claude_home,
            PathBuf::from(CLAUDE_EXECUTABLE),
            clock,
            pins,
            hooks,
            registry,
        )
        .await
    }

    /// Accounts whose Claude sign-in probes run `claude_cli`, the executable the
    /// Claude worker itself runs.
    #[expect(
        clippy::too_many_arguments,
        reason = "composition passes each root, executable and port explicitly"
    )]
    pub async fn compose_with_claude_cli(
        root: &Path,
        default_home: &Path,
        default_claude_home: &Path,
        claude_cli: PathBuf,
        clock: Arc<dyn RuntimeClock>,
        pins: ProviderSessionAccountPinStore,
        hooks: H,
        registry: impl FnOnce(HostAccountAdapters) -> R,
    ) -> std::io::Result<Self> {
        let store = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE))
            .await
            .map_err(std::io::Error::other)?;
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
        let claude = Arc::new(
            compose_claude(
                root,
                default_claude_home.to_owned(),
                claude_cli,
                clock.clone(),
            )
            .await?,
        );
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
            }),
            300_000,
        );
        Ok(Self {
            controller,
            pins,
            homes,
            adapter,
            lifecycle,
            claude,
        })
    }

    #[cfg(feature = "runtime-test-support")]
    pub fn enrolled_machine_for_test(&self) -> &workspace_ids::MachineId {
        &self.pins.machine
    }

    pub fn controller(
        &self,
    ) -> &AccountController<AccountStore, ProviderSessionAccountPinStore, H, R> {
        &self.controller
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
        let spec = self.launch(id, session, LaunchMode::Create).await?;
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
        let mut lifecycle = self.lifecycle.lock().await;
        let epoch = lifecycle.bind_probed_door(&home)?;
        let spec = self.adapter.launch_spec(&profile, epoch, mode).await?;
        Ok(lifecycle.bind_session_launch(session, id, spec)?)
    }

    /// Each harness keeps its own door fence; a warm turn checks the pinned profile's.
    pub(crate) async fn validate_warm_dispatch_for(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
    ) -> Result<(), HarnessAccountsError> {
        let harness = self
            .controller
            .store()
            .load_profile(id)
            .await?
            .map(|profile| profile.harness)
            .ok_or(ControllerError::OutsideScope)?;
        match harness {
            AccountHarnessKind::Codex => self
                .lifecycle
                .lock()
                .await
                .validate_warm_dispatch(session, id)?,
            AccountHarnessKind::Claude => self.claude.validate_warm_dispatch(session, id)?,
            AccountHarnessKind::Antigravity
            | AccountHarnessKind::GrokBuild
            | AccountHarnessKind::Cursor => return Err(AdapterPortError::NotSupported.into()),
        }
        Ok(())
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
        self.validate_warm_dispatch_for(session, id).await?;
        Ok((id, guard))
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

/// Claude's default home sits beside Codex's: `~/.codex` pairs with `~/.claude`.
fn default_claude_home_beside(codex_home: &Path) -> std::io::Result<PathBuf> {
    codex_home
        .parent()
        .map(|home| home.join(".claude"))
        .ok_or_else(|| std::io::Error::other("Codex home has no parent for the Claude home"))
}

pub(crate) async fn compose_host_accounts(
    root: &Path,
    default_home: &Path,
    clock: Arc<dyn RuntimeClock>,
    pins: ProviderSessionAccountPinStore,
    hooks: Hooks,
    claude_cli: Option<PathBuf>,
) -> std::io::Result<Arc<HarnessAccountsRuntime>> {
    HarnessAccountsRuntime::compose_with_claude_cli(
        root,
        default_home,
        &default_claude_home_beside(default_home)?,
        claude_cli.unwrap_or_else(|| PathBuf::from(CLAUDE_EXECUTABLE)),
        clock,
        pins,
        hooks,
        HostAccountAdapterRegistry::new,
    )
    .await
    .map(Arc::new)
}
