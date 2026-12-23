#![deny(clippy::wildcard_enum_match_arm)]
use crate::{AccountExhaustionNoticeBridge, ProviderSessionAccountPinStore};
use codex_account_adapter::{
    AppServerLifecycleOwner, CodexAccountAdapter, CodexAdapterError, CodexHomeManager,
    CodexLaunchSpec, UnixSocketCodexConnector,
};
use router_clock::RuntimeClock;
use std::{path::Path, sync::Arc, time::Duration};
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
use tokio::sync::Mutex;
use workspace_ids::SessionRef;

type Adapter = CodexAccountAdapter<UnixSocketCodexConnector>;
use cursor_account_adapter::{
    CursorAccountAdapter, CursorProfileHomeManager, CursorSessionCoordinator, SystemCursorCliPort,
};
use grok_account_adapter::{
    GrokAccountAdapter, GrokProfileHomeManager, GrokSessionCoordinator, SystemGrokCliPort,
};
use switchboard_credential_custody::{
    CoreDataKeyCustody, CustodyError, DataKeyCreation, HarnessTokenSealer, HeldVaultCustodyPort,
    SecretCustodyBackend,
};

type Hooks = Arc<StartupNoticeBridge>;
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

fn open_token_custody(
    root: &Path,
    now_ms: i64,
) -> Result<(Arc<dyn SecretCustodyBackend>, Arc<HarnessTokenSealer>), CustodyError> {
    let directory = root.join("harness-token-custody");
    #[cfg(all(target_os = "macos", not(any(test, feature = "runtime-test-support"))))]
    let (backend, id) = switchboard_credential_custody::open_harness_keychain(&directory, now_ms)?;
    #[cfg(any(not(target_os = "macos"), test, feature = "runtime-test-support"))]
    let (backend, id) = {
        let sealed =
            switchboard_credential_custody::SealedFileCustodyBackend::open(directory, now_ms)?;
        let id = sealed.store_id();
        (Arc::new(sealed) as Arc<dyn SecretCustodyBackend>, id)
    };
    let key = CoreDataKeyCustody::new(backend.as_ref(), id).load(DataKeyCreation::MayCreate)?;
    Ok((backend, Arc::new(HarnessTokenSealer::from_key(key))))
}
type Launch = (AccountProfileId, CodexLaunchSpec, ReservationGuard);

#[derive(Debug, thiserror::Error)]
pub enum HarnessAccountsError {
    #[error(transparent)]
    Controller(#[from] ControllerError),
    #[error(transparent)]
    Adapter(#[from] CodexAdapterError),
    #[error(transparent)]
    Port(#[from] AdapterPortError),
    #[error("{0}")]
    Exhausted(String),
    #[error(transparent)]
    Grok(#[from] grok_account_adapter::GrokAdapterError),
    #[error(transparent)]
    Cursor(#[from] cursor_account_adapter::CursorAdapterError),
}

pub struct HostAccountAdapterRegistry {
    codex: Arc<Adapter>,
    grok: Arc<GrokSessionCoordinator>,
    cursor: Arc<CursorSessionCoordinator>,
}
impl AccountAdapterRegistry for HostAccountAdapterRegistry {
    async fn runtime_status(&self, p: &AccountProfile) -> Result<RuntimeStatus, AdapterPortError> {
        if p.home != ProfileHomeKind::ManagedIsolated {
            return Err(AdapterPortError::NotSupported);
        }
        let (auth, (runtime_alive, cooldown_until_ms)) = match p.harness {
            AccountHarnessKind::Codex => (self.codex.probe_auth(p).await?, (true, None)),
            AccountHarnessKind::GrokBuild => (
                self.grok.adapter().probe_auth(p).await?,
                self.grok.runtime_status(p.profile_id)?,
            ),
            AccountHarnessKind::Cursor => (
                self.cursor.adapter().probe_auth(p).await?,
                self.cursor.runtime_status(p.profile_id)?,
            ),
            AccountHarnessKind::Claude | AccountHarnessKind::Antigravity => {
                return Err(AdapterPortError::NotSupported);
            }
        };
        let principal = match auth {
            AuthProbeResult::Authenticated { .. } => PrincipalHealth::Authenticated,
            AuthProbeResult::SignedOut => PrincipalHealth::SignedOut,
            AuthProbeResult::ReauthRequired { .. } => PrincipalHealth::ReauthRequired,
            AuthProbeResult::PrincipalMismatch { .. } => PrincipalHealth::PrincipalMismatch,
            AuthProbeResult::Unavailable => PrincipalHealth::Unavailable,
        };
        Ok(RuntimeStatus {
            principal,
            runtime_alive,
            cooldown_until_ms,
        })
    }
    async fn initial_quota(
        &self,
        p: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        match p.harness {
            AccountHarnessKind::Codex => self.codex.probe_quota(p).await,
            AccountHarnessKind::GrokBuild => self.grok.adapter().probe_quota(p).await,
            AccountHarnessKind::Cursor => self.cursor.adapter().probe_quota(p).await,
            AccountHarnessKind::Claude | AccountHarnessKind::Antigravity => {
                Err(AdapterPortError::NotSupported)
            }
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
    pub(crate) lifecycle: Mutex<AppServerLifecycleOwner>,
}

impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> HarnessAccountsRuntime<R, H> {
    pub async fn compose(
        root: &Path,
        default_home: &Path,
        clock: Arc<dyn RuntimeClock>,
        pins: ProviderSessionAccountPinStore,
        hooks: H,
        registry: impl FnOnce(HostAccountAdapterRegistry) -> R,
    ) -> std::io::Result<Self> {
        Self::compose_with_cli_paths(
            root,
            default_home,
            clock,
            pins,
            hooks,
            registry,
            (None, None),
        )
        .await
    }
    pub async fn compose_with_cli_paths(
        root: &Path,
        default_home: &Path,
        clock: Arc<dyn RuntimeClock>,
        pins: ProviderSessionAccountPinStore,
        hooks: H,
        registry: impl FnOnce(HostAccountAdapterRegistry) -> R,
        (grok_cli, cursor_cli): (Option<std::path::PathBuf>, Option<std::path::PathBuf>),
    ) -> std::io::Result<Self> {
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
        let now = clock.utc_now().timestamp_millis();
        let (backend, sealer) =
            tokio::task::spawn_blocking(move || open_token_custody(&managed_root, now))
                .await
                .map_err(std::io::Error::other)?
                .map_err(std::io::Error::other)?;
        let grok = Arc::new(GrokSessionCoordinator::new(
            GrokAccountAdapter::new(
                grok_homes,
                clock.clone(),
                grok_cli.unwrap_or_else(|| ambient.join(".local/bin/grok")),
                SystemGrokCliPort,
                HeldVaultCustodyPort,
                backend.clone(),
                sealer.clone(),
            ),
            Duration::from_secs(1),
        ));
        let cursor = Arc::new(CursorSessionCoordinator::new(
            CursorAccountAdapter::new(
                cursor_homes,
                clock.clone(),
                cursor_cli.unwrap_or_else(|| ambient.join(".local/bin/agent")),
                SystemCursorCliPort,
                HeldVaultCustodyPort,
                backend,
                sealer,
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
        let lifecycle = Mutex::new(AppServerLifecycleOwner::new(
            clock.clone(),
            Duration::from_secs(1),
        ));
        let controller = AccountController::new(
            clock,
            entropy,
            store,
            pins.clone(),
            hooks,
            registry(HostAccountAdapterRegistry {
                codex: adapter.clone(),
                cursor: cursor.clone(),
                grok: grok.clone(),
            }),
            300_000,
        );
        pins.bind_accounts(controller.store_handle())
            .map_err(std::io::Error::other)?;
        Ok(Self {
            controller,
            grok,
            cursor,
            pins,
            homes,
            adapter,
            lifecycle,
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
            .map_err(|err| match &err {
                ControllerError::Selection(reason) => HarnessAccountsError::Exhausted(
                    format_human_exhaustion_refusal(request.scope, reason),
                ),
                ControllerError::OutsideScope
                | ControllerError::Stale
                | ControllerError::Pinned(_)
                | ControllerError::Floor(_)
                | ControllerError::Port(_) => err.into(),
            })?;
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
            AccountHarnessKind::GrokBuild => self.grok.validate_warm_dispatch(session, id)?,
            AccountHarnessKind::Cursor => self.cursor.validate_warm_dispatch(session, id)?,
            AccountHarnessKind::Claude | AccountHarnessKind::Antigravity => {
                return Err(AdapterPortError::NotSupported.into());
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
    providers: &mut [crate::ExternalProviderStartup],
) -> std::io::Result<Arc<HarnessAccountsRuntime>> {
    let mut cursor_cli = None;
    for provider in providers {
        provider.resolve_managed_cursor()?;
        if let crate::ExternalProviderStartup::Launch(binding) = provider
            && binding.provider == collaboration_protocol::ProviderKind::Cursor
        {
            cursor_cli = Some(binding.launch.executable.clone());
        }
    }
    HarnessAccountsRuntime::compose_with_cli_paths(
        root,
        default_home,
        clock,
        pins,
        hooks,
        std::convert::identity,
        (None, cursor_cli),
    )
    .await
    .map(Arc::new)
}
