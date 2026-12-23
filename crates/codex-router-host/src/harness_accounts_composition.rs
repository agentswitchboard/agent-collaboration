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
type Hooks = ExhaustionDispatch<AccountExhaustionNoticeBridge>;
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
}

pub struct HostAccountAdapterRegistry(Arc<Adapter>);
impl AccountAdapterRegistry for HostAccountAdapterRegistry {
    async fn runtime_status(&self, p: &AccountProfile) -> Result<RuntimeStatus, AdapterPortError> {
        if p.harness != AccountHarnessKind::Codex || p.home != ProfileHomeKind::ManagedIsolated {
            return Err(AdapterPortError::NotSupported);
        }
        let principal = match self.0.probe_auth(p).await? {
            AuthProbeResult::Authenticated { .. } => PrincipalHealth::Authenticated,
            AuthProbeResult::SignedOut => PrincipalHealth::SignedOut,
            AuthProbeResult::ReauthRequired { .. } => PrincipalHealth::ReauthRequired,
            AuthProbeResult::PrincipalMismatch { .. } => PrincipalHealth::PrincipalMismatch,
            AuthProbeResult::Unavailable => PrincipalHealth::Unavailable,
        };
        Ok(RuntimeStatus {
            principal,
            runtime_alive: true,
            cooldown_until_ms: None,
        })
    }
    async fn initial_quota(
        &self,
        p: &AccountProfile,
    ) -> Result<ProfileQuotaHealth, AdapterPortError> {
        self.0.probe_quota(p).await
    }
}

pub struct HarnessAccountsRuntime<R = HostAccountAdapterRegistry, H = Hooks> {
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
        registry: impl FnOnce(Arc<Adapter>) -> R,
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
            registry(adapter.clone()),
            300_000,
        );
        Ok(Self {
            controller,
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
        self.lifecycle
            .lock()
            .await
            .validate_warm_dispatch(session, id)?;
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

pub(crate) async fn compose_host_accounts(
    root: &Path,
    default_home: &Path,
    clock: Arc<dyn RuntimeClock>,
    pins: ProviderSessionAccountPinStore,
    bridge: AccountExhaustionNoticeBridge,
) -> std::io::Result<Arc<HarnessAccountsRuntime>> {
    let hooks = ExhaustionDispatch::new(pins.machine.clone(), bridge);
    HarnessAccountsRuntime::compose(
        root,
        default_home,
        clock,
        pins,
        hooks,
        HostAccountAdapterRegistry,
    )
    .await
    .map(Arc::new)
}
