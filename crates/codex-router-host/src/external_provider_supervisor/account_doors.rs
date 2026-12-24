//! Compose account-specific ACP connections with the same binding permit.
use super::claude_managed_doors::{ClaudeCreate, ClaudeLoad, ClaudeManagedTopology, ClaudeSpawner};
use super::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ExternalProviderBinding, ExternalProviderSupervisor,
    OperationId, ProviderOperationEffect, RuntimeBinding, SessionRef, SupervisorInner, failure,
};
use crate::provider_session_setup::BindingSessionSetup;
use claude_account_adapter::ClaudePoolError;
use codex_router_antigravity_pool::{DispatchLease, DoorEpoch, PoolError};
use std::sync::Arc;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use crate::external_provider_supervisor::{AccountDoorStarter, ProfileLaunch};
use crate::provider_session_setup::session_work_roots::ProviderWorkRoots;
use crate::session_owner_door::SessionOwnerSnapshotObserver;
use codex_router_antigravity_pool::{AccountSlotTable, AntigravityAccountPool};
use collaboration_protocol::ProviderBindingIdentity;
use std::sync::{
    Mutex as StdMutex, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use uuid::Uuid;

pub(super) type AttachDoorHook = dyn Fn(&RuntimeBinding) + Send + Sync;
type DoorTable = AccountSlotTable<RuntimeBinding, EndpointAttachments>;

#[derive(Default)]
pub(crate) struct EndpointAttachments {
    pub(super) work_roots: ProviderWorkRoots,
    pub(super) snapshot_observers: Vec<Arc<dyn SessionOwnerSnapshotObserver>>,
    pub(super) approval_hook: Option<Arc<AttachDoorHook>>,
}

// Publication and hook installation share one lock. A door receives only
// observers appended since it was last visited.
pub(super) fn apply_attachments_to_door(hooks: &EndpointAttachments, door: &RuntimeBinding) {
    if let Some(attach) = &hooks.approval_hook {
        door.approval_installed.get_or_init(|| attach(door));
    }
    let installed = door.observers_installed.load(Ordering::Relaxed);
    for observer in hooks.snapshot_observers.iter().skip(installed) {
        door.owners.install_snapshot_observer(observer.clone());
    }
    door.observers_installed
        .store(hooks.snapshot_observers.len(), Ordering::Relaxed);
}

enum EndpointTopology {
    Single {
        door: Arc<RuntimeBinding>,
        hooks: StdMutex<EndpointAttachments>,
    },
    MultiAccount {
        pool: Arc<AntigravityAccountPool>,
        starter: Arc<dyn AccountDoorStarter>,
        table: Arc<DoorTable>,
        join_failed: Arc<AtomicBool>,
        exit_watchers: TaskTracker,
    },
    ClaudeManaged(Arc<ClaudeManagedTopology>),
}

pub(super) struct EndpointEntry {
    pub(super) identity: ProviderBindingIdentity,
    pub(super) requested_modes: Arc<BindingSessionSetup>,
    owner_sequence: Arc<AtomicU64>,
    topology: EndpointTopology,
}

impl EndpointEntry {
    pub(super) fn new(
        door: Arc<RuntimeBinding>,
        owner_sequence: Arc<AtomicU64>,
    ) -> Result<Self, &'static str> {
        let topology = if let Some(profile) = &door.profile {
            let join_failed = Arc::new(AtomicBool::new(false));
            let failed = join_failed.clone();
            let table = Arc::new(DoorTable::new(
                profile.pool.clone(),
                EndpointAttachments::default(),
                apply_attachments_to_door,
                move |door| {
                    let failed = failed.clone();
                    async move {
                        door.retirement.cancel();
                        door.owners.shutdown().await;
                        if matches!(
                            door.connection.shutdown().await,
                            super::ConnectionShutdown::OwnerFailedToJoin
                        ) {
                            failed.store(true, Ordering::Release);
                        }
                    }
                },
            ));
            EndpointTopology::MultiAccount {
                pool: profile.pool.clone(),
                starter: profile.starter.clone(),
                table,
                join_failed,
                exit_watchers: TaskTracker::new(),
            }
        } else if let Some(boot) = &door.claude {
            EndpointTopology::ClaudeManaged(ClaudeManagedTopology::new(boot, door.clone()))
        } else {
            EndpointTopology::Single {
                door: door.clone(),
                hooks: StdMutex::default(),
            }
        };
        let entry = Self {
            identity: door.identity.clone(),
            requested_modes: door.session_setup.clone(),
            owner_sequence,
            topology,
        };
        if door.profile.is_some() {
            entry.install_boot(door)?;
        }
        Ok(entry)
    }
    pub(super) fn install_boot(&self, door: Arc<RuntimeBinding>) -> Result<(), &'static str> {
        let EndpointTopology::MultiAccount {
            pool,
            table,
            exit_watchers,
            ..
        } = &self.topology
        else {
            return Err("external provider endpoint binding must be unique");
        };
        let profile = door.profile.as_ref().ok_or("expected account profile")?;
        if !Arc::ptr_eq(&profile.pool, pool) || self.identity != door.identity {
            return Err("account does not belong to this provider endpoint");
        }
        let id = profile.id;
        let epoch = table
            .install_boot(id, profile.revision, door.clone())
            .map_err(|_| "invalid account slot")?;
        watch_door_exit(
            exit_watchers,
            Arc::downgrade(table),
            id,
            epoch,
            door.retirement.clone(),
        );
        Ok(())
    }
    pub(super) fn owner_sequence(&self) -> Arc<AtomicU64> {
        self.owner_sequence.clone()
    }
    pub(super) fn pool(&self) -> Option<&Arc<AntigravityAccountPool>> {
        match &self.topology {
            EndpointTopology::Single { .. } | EndpointTopology::ClaudeManaged(_) => None,
            EndpointTopology::MultiAccount { pool, .. } => Some(pool),
        }
    }
    pub(super) fn table(&self) -> Option<&Arc<DoorTable>> {
        match &self.topology {
            EndpointTopology::Single { .. } | EndpointTopology::ClaudeManaged(_) => None,
            EndpointTopology::MultiAccount { table, .. } => Some(table),
        }
    }
    /// The managed Claude topology, when this endpoint runs sessions under accounts.
    pub(super) fn claude(&self) -> Option<&Arc<ClaudeManagedTopology>> {
        match &self.topology {
            EndpointTopology::ClaudeManaged(topology) => Some(topology),
            EndpointTopology::Single { .. } | EndpointTopology::MultiAccount { .. } => None,
        }
    }
    pub(super) fn is_active(&self) -> bool {
        match &self.topology {
            EndpointTopology::Single { door, .. } => !door.retirement.is_cancelled(),
            EndpointTopology::MultiAccount { pool, .. } => !pool.is_endpoint_retired(),
            EndpointTopology::ClaudeManaged(topology) => topology.pool.is_open(),
        }
    }
    pub(super) fn single(&self) -> Option<&Arc<RuntimeBinding>> {
        match &self.topology {
            EndpointTopology::Single { door, .. } => Some(door),
            EndpointTopology::MultiAccount { .. } | EndpointTopology::ClaudeManaged(_) => None,
        }
    }
    pub(super) fn live_doors(&self) -> Vec<Arc<RuntimeBinding>> {
        let mut doors = match &self.topology {
            EndpointTopology::Single { door, .. } => vec![door.clone()],
            EndpointTopology::MultiAccount { table, .. } => table.live_doors(),
            EndpointTopology::ClaudeManaged(topology) => {
                let doors = topology.pool.live_doors();
                doors.into_iter().map(|door| door.0).collect()
            }
        };
        doors.retain(|d| !d.retirement.is_cancelled());
        doors
    }
    pub(super) fn install_attachment(&self, record: impl FnOnce(&mut EndpointAttachments)) {
        match &self.topology {
            EndpointTopology::Single { door, hooks } => {
                let mut hooks = hooks.lock().unwrap_or_else(PoisonError::into_inner);
                record(&mut hooks);
                if !door.retirement.is_cancelled() {
                    apply_attachments_to_door(&hooks, door);
                }
            }
            EndpointTopology::MultiAccount { table, .. } => table.install_attachment(record),
            EndpointTopology::ClaudeManaged(topology) => topology.pool.install_attachment(record),
        }
    }
    fn with_hooks<T>(&self, read: impl FnOnce(&EndpointAttachments) -> T) -> T {
        match &self.topology {
            EndpointTopology::Single { hooks, .. } => {
                read(&hooks.lock().unwrap_or_else(PoisonError::into_inner))
            }
            EndpointTopology::MultiAccount { table, .. } => table.with_hooks(read),
            EndpointTopology::ClaudeManaged(topology) => topology.pool.with_attachments(read),
        }
    }
    pub(super) fn work_roots(&self) -> ProviderWorkRoots {
        self.with_hooks(|h| h.work_roots.clone())
    }

    pub(super) async fn shutdown(&self) -> super::ConnectionShutdown {
        match &self.topology {
            EndpointTopology::Single { door, .. } => {
                door.owners.shutdown().await;
                door.connection.shutdown().await
            }
            EndpointTopology::MultiAccount {
                table,
                join_failed,
                exit_watchers,
                ..
            } => {
                table.shutdown().await;
                exit_watchers.close();
                exit_watchers.wait().await;
                if join_failed.load(Ordering::Acquire) {
                    super::ConnectionShutdown::OwnerFailedToJoin
                } else {
                    super::ConnectionShutdown::Stopped
                }
            }
            EndpointTopology::ClaudeManaged(topology) => topology.shutdown().await,
        }
    }

    async fn ensure_session_pin(
        &self,
        store: &super::Mutex<super::ProviderOperationStore>,
        target: &SessionRef,
    ) -> Result<Option<Uuid>, PoolError> {
        let Some(pool) = self.pool() else {
            return Ok(None);
        };
        let session = String::from(target.session_id.clone());
        if let Ok(id) = pool.pin(&session) {
            return Ok(Some(id));
        }
        let id = store
            .lock()
            .await
            .session_record(target)
            .await
            .map_err(|_| PoolError::Unavailable)?
            .and_then(|row| row.antigravity_account_id)
            .ok_or(PoolError::Unavailable)?;
        pool.record_pin(session, id)?;
        Ok(Some(id))
    }
}

fn watch_door_exit(
    watchers: &TaskTracker,
    table: std::sync::Weak<DoorTable>,
    id: Uuid,
    epoch: DoorEpoch,
    retirement: CancellationToken,
) {
    let on_exit = move || {
        if let Some(table) = table.upgrade() {
            table.on_exit(id, epoch);
        }
    };
    // An already-exited child must be fenced before the starter can publish it.
    if retirement.is_cancelled() {
        on_exit();
    } else {
        watchers.spawn(async move {
            retirement.cancelled().await;
            on_exit();
        });
    }
}

pub(super) fn compose_door(
    binding: ExternalProviderBinding,
    clock: &Arc<dyn router_clock::RuntimeClock>,
    store: &Arc<tokio::sync::Mutex<switchboard_session_store::ProviderOperationStore>>,
    owner_hub: &Arc<switchboard_session_events::ProviderSessionEventHub>,
    mcp_tokens: &Option<Arc<collaboration_service::SessionMcpTokenRegistry>>,
    owner_sequence: Arc<AtomicU64>,
    requested_modes: Arc<BindingSessionSetup>,
) -> Arc<RuntimeBinding> {
    #[cfg(any(test, feature = "test-support"))]
    let owner_door_slot = binding.test_support.owner_door_slot.clone();
    let door_tokens = mcp_tokens.clone();
    let build_door = || {
        let owners = crate::session_owner_door::SessionOwnerDoor::new(
            #[cfg(any(test, feature = "test-support"))]
            binding.test_support.hold_writer_capacity,
            |tasks| binding.connection.session_provider(tasks),
            clock.clone(),
            store.clone(),
            owner_hub.clone(),
            binding.retirement.clone(),
            #[cfg(any(test, feature = "test-support"))]
            binding.test_support.preparation_fixture,
        )
        .with_owner_sequence(owner_sequence)
        .with_mcp_tokens(door_tokens);
        #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
        let owners = owners.with_work_observer(binding.work_observer);
        let owners = Arc::new(owners);
        binding.ingress.attach(&owners);
        owners
    };
    #[cfg(not(any(test, feature = "test-support")))]
    let owners = build_door();
    #[cfg(any(test, feature = "test-support"))]
    let owners = {
        let owners = owner_door_slot.get().cloned().unwrap_or_else(build_door);
        let _existing = owner_door_slot.set(owners.clone());
        owners
    };

    Arc::new(RuntimeBinding {
        identity: binding.identity,
        profile: binding.profile,
        claude: binding.claude,
        connection: binding.connection,
        retirement: binding.retirement,
        session_setup: requested_modes,
        approval_installed: Default::default(),
        observers_installed: Default::default(),
        #[cfg(any(test, feature = "test-support"))]
        owner_door_slot,
        owners,
    })
}

impl SupervisorInner {
    pub(super) fn for_session(&self, target: &SessionRef) -> Option<Arc<RuntimeBinding>> {
        let entry = self.endpoints.get(&target.endpoint)?;
        if let Some(door) = entry.single() {
            return Some(door.clone());
        }
        if let Some(claude) = entry.claude() {
            return claude.door_for(target);
        }
        entry.table()?.get(self.pin(target)?)
    }
    pub(super) fn live_doors(&self) -> Vec<Arc<RuntimeBinding>> {
        self.endpoints
            .values()
            .flat_map(EndpointEntry::live_doors)
            .collect()
    }
    pub(super) fn pin(&self, target: &SessionRef) -> Option<Uuid> {
        self.endpoints
            .get(&target.endpoint)?
            .pool()?
            .pin(&String::from(target.session_id.clone()))
            .ok()
    }
    pub(super) async fn ensure_session_pin(
        &self,
        target: &SessionRef,
    ) -> Result<Option<Uuid>, PoolError> {
        let Some(entry) = self.endpoints.get(&target.endpoint) else {
            return Ok(None);
        };
        entry.ensure_session_pin(&self.store, target).await
    }
    pub(super) async fn account_door(
        &self,
        entry: &EndpointEntry,
        id: Uuid,
        lease: &DispatchLease,
    ) -> Result<Arc<RuntimeBinding>, PoolError> {
        let EndpointTopology::MultiAccount {
            pool,
            table,
            starter,
            exit_watchers,
            ..
        } = &entry.topology
        else {
            return Err(PoolError::Unavailable);
        };
        let weak = Arc::downgrade(table);
        let watchers = exit_watchers.clone();
        let profile = ProfileLaunch {
            pool: pool.clone(),
            id,
            revision: lease.revision,
            starter: starter.clone(),
        };
        let identity = entry.identity.clone();
        let permit = self.uncertainty.slot(&identity.endpoint);
        let clock = self.clock.clone();
        let store = self.store.clone();
        let hub = self.owner_hub.clone();
        let tokens = self.mcp_tokens.clone();
        let sequence = entry.owner_sequence();
        let modes = entry.requested_modes.clone();
        table
            .ensure_door_for_revision(id, lease, move |epoch| async move {
                let started = profile.starter.start_account_door(id, epoch).await?;
                let mut binding = started(identity);
                watch_door_exit(&watchers, weak, id, epoch, binding.retirement.clone());
                binding.profile = Some(profile);
                let door = compose_door(binding, &clock, &store, &hub, &tokens, sequence, modes);
                door.owners.install_binding_permit(permit);
                Ok(door)
            })
            .await
    }
}

impl ExternalProviderSupervisor {
    #[cfg(any(test, feature = "runtime-test-support"))]
    pub fn antigravity_pool_for_test(
        &self,
        endpoint: &collaboration_protocol::EndpointRef,
    ) -> Option<Arc<AntigravityAccountPool>> {
        self.inner.endpoints.get(endpoint)?.pool().cloned()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn provider_cache_warm_model_for_test(
        &self,
        target: &SessionRef,
    ) -> Option<provider_session_machines::session_setting_machine::SettingValueId> {
        let ledger = self
            .inner
            .endpoints
            .get(&target.endpoint)?
            .with_hooks(|h| {
                h.snapshot_observers
                    .iter()
                    .find_map(|o| o.model_ledger_for_test())
            })?;
        ledger.model_for_local_session(&String::from(target.session_id.clone()))
    }

    pub(super) async fn passive_warm_door(
        &self,
        target: &SessionRef,
    ) -> Option<(Arc<RuntimeBinding>, Option<DispatchLease>)> {
        let entry = self.inner.endpoints.get(&target.endpoint)?;
        if let Some(door) = entry.single() {
            return entry.is_active().then(|| (door.clone(), None));
        }
        // A managed Claude session warms only on its own pinned profile's live worker.
        if let Some(claude) = entry.claude() {
            return claude.door_for(target).map(|door| (door, None));
        }
        let id = self.inner.pin(target)?;
        let table = entry.table()?;
        let (revision, epoch, _) = table.passive_live_door(id)?;
        let lease = entry
            .pool()?
            .try_live_dispatch_lease(id, revision)
            .await
            .ok()?;
        let (current, active, door) = table.passive_live_door(id)?;
        (epoch == active && current == revision && !door.retirement.is_cancelled())
            .then_some((door, Some(lease)))
    }

    #[expect(clippy::result_large_err, reason = "Retain the typed dispatch refusal")]
    pub(super) async fn hydrate_dispatch_pin(
        &self,
        target: &SessionRef,
        operation: &OperationId,
    ) -> Result<(), ConversationOperationFailure> {
        // Closing or cancelling needs only the worker the session is live on.
        if let Some((_, claude)) = self.inner.claude_endpoint(&target.endpoint) {
            return claude
                .door_for(target)
                .map(|_| ())
                .ok_or_else(|| claude_failure(&ClaudePoolError::NotLoaded, operation, target));
        }
        self.inner
            .ensure_session_pin(target)
            .await
            .map(|_| ())
            .map_err(|err| pool_failure(err, operation, Some(target.clone())))
    }

    #[expect(clippy::result_large_err, reason = "Retain the typed dispatch refusal")]
    pub(super) async fn fence_prompt(
        &self,
        target: &SessionRef,
        operation: &OperationId,
    ) -> Result<Option<DispatchLease>, ConversationOperationFailure> {
        let lease = self.fence_dispatch(target, operation).await?;
        if let Some(entry) = self.inner.for_session(target)
            && let Some(profile) = &entry.profile
        {
            let action = profile.pool.prompt_fence_action(
                profile.id,
                &String::from(target.session_id.clone()),
                entry.owners.existing(target).is_some(),
            );
            match action {
                codex_router_antigravity_pool::PromptFenceAction::UseActive => {}
                codex_router_antigravity_pool::PromptFenceAction::RestorePinned => {
                    let unavailable =
                        || pool_failure(PoolError::Unavailable, operation, Some(target.clone()));
                    let owner = self.session_owner_for(target).map_err(|_| unavailable())?;
                    let attempt = codex_router_state::antigravity_accounts::new_identity(
                        self.inner.clock.utc_now(),
                    )
                    .map_err(|_| unavailable())?;
                    let outcome = owner.restore_for_delivery(attempt).await;
                    profile
                        .pool
                        .prompt_restore_decision(
                            outcome.as_ref().ok().map(|settled| &settled.reply),
                        )
                        .map_err(|error| pool_failure(error, operation, Some(target.clone())))?;
                }
            }
        }
        Ok(lease)
    }
    pub(super) fn session_door(
        &self,
        target: &SessionRef,
    ) -> Option<Arc<crate::session_owner_door::SessionOwnerDoor>> {
        Some(self.inner.for_session(target)?.owners.clone())
    }
    #[expect(
        clippy::result_large_err,
        reason = "Return the existing typed failure on the public admission path"
    )]
    pub(crate) async fn fence_dispatch(
        &self,
        target: &SessionRef,
        operation: &OperationId,
    ) -> Result<Option<DispatchLease>, ConversationOperationFailure> {
        if let Some((_, claude)) = self.inner.claude_endpoint(&target.endpoint) {
            let refusal = |error| claude_failure(&error, operation, target);
            let session = claude.session(target).map_err(refusal)?;
            claude
                .pool
                .admit_dispatch(&session)
                .await
                .map_err(refusal)?;
            return Ok(None);
        }
        let refusal = |error| pool_failure(error, operation, Some(target.clone()));
        let Some(id) = self
            .inner
            .ensure_session_pin(target)
            .await
            .map_err(refusal)?
        else {
            return Ok(None);
        };
        let entry = self
            .inner
            .endpoints
            .get(&target.endpoint)
            .ok_or_else(|| refusal(PoolError::Unavailable))?;
        let pool = entry
            .pool()
            .ok_or_else(|| refusal(PoolError::Unavailable))?;
        let session = String::from(target.session_id.clone());
        if pool.is_endpoint_retired() {
            return Err(refusal(PoolError::EndpointRetired));
        }
        let lease = pool.dispatch_lease(id).await.map_err(refusal)?;
        let door = self
            .inner
            .account_door(entry, id, &lease)
            .await
            .map_err(refusal)?;
        if door.retirement.is_cancelled() {
            let account = pool.account(id).map_err(refusal)?;
            return Err(refusal(PoolError::RuntimeRetired(
                account.label.as_str().to_owned(),
            )));
        }
        if let Some(catalog) = self.owner_session_catalog(target).await
            && let Some(model) = catalog.effective_settings().model
        {
            pool.set_session_family(
                session,
                codex_router_antigravity_pool::ModelFamily::for_model(Some(&model)),
            );
        }
        Ok(Some(lease))
    }
}
impl ExternalProviderSupervisor {
    /// Admit a load or resume of a known session. A managed Claude session is placed
    /// on its pinned profile's worker, started if none is running, and the ticket
    /// must be confirmed once the worker holds the session.
    #[expect(clippy::result_large_err, reason = "Retain the typed dispatch refusal")]
    pub(crate) async fn fence_load(
        &self,
        target: &SessionRef,
        operation: &OperationId,
    ) -> Result<(Option<DispatchLease>, Option<ClaudeLoad>), ConversationOperationFailure> {
        let Some((entry, topology)) = self.inner.claude_endpoint(&target.endpoint) else {
            return Ok((self.fence_dispatch(target, operation).await?, None));
        };
        let refusal = |error| claude_failure(&error, operation, target);
        let session = topology.session(target).map_err(refusal)?;
        let spawner = ClaudeSpawner {
            inner: &self.inner,
            entry,
            topology,
        };
        let load = topology.pool.begin_load(&session, &spawner).await;
        Ok((None, load.map_err(refusal)?))
    }
}

impl SupervisorInner {
    fn claude_endpoint(
        &self,
        endpoint: &collaboration_protocol::EndpointRef,
    ) -> Option<(&EndpointEntry, &Arc<ClaudeManagedTopology>)> {
        let entry = self.endpoints.get(endpoint)?;
        Some((entry, entry.claude()?))
    }

    pub(super) fn claude_session(
        &self,
        target: &SessionRef,
    ) -> Result<workspace_ids::SessionRef, ClaudePoolError> {
        self.claude_endpoint(&target.endpoint)
            .ok_or(ClaudePoolError::NotLoaded)?
            .1
            .session(target)
    }

    /// The worker a new managed Claude session is created on.
    pub(super) async fn claude_door_for_create(
        &self,
        entry: &EndpointEntry,
        topology: &Arc<ClaudeManagedTopology>,
        model: Option<&str>,
    ) -> Result<(Arc<RuntimeBinding>, ClaudeCreate), ClaudePoolError> {
        let spawner = ClaudeSpawner {
            inner: self,
            entry,
            topology,
        };
        let (door, create) = topology.pool.begin_create(model, &spawner).await?;
        Ok((door.0, create))
    }

    /// The session closed: a managed account stops counting it.
    pub(super) fn on_session_closed(&self, target: &SessionRef) {
        if let Some((_, claude)) = self.claude_endpoint(&target.endpoint)
            && let Ok(session) = claude.session(target)
        {
            claude.pool.close_session(&session);
        }
    }
}

fn claude_failure(
    error: &ClaudePoolError,
    operation: &OperationId,
    target: &SessionRef,
) -> ConversationOperationFailure {
    failure(
        ConversationOperationFailureKind::Unavailable,
        ConversationOperationFailureStage::Validation,
        ProviderOperationEffect::None,
        &error.to_string(),
        operation.clone(),
        Some(target.clone()),
    )
}

pub(super) fn pool_failure(
    error: PoolError,
    operation: &OperationId,
    target: Option<SessionRef>,
) -> ConversationOperationFailure {
    let kind = match error {
        PoolError::Busy => ConversationOperationFailureKind::Busy,
        PoolError::Authentication(_) | PoolError::Reauthenticating(_) => {
            ConversationOperationFailureKind::AuthenticationRequired
        }
        PoolError::NoEligible(_)
        | PoolError::RuntimeRetired(_)
        | PoolError::EndpointRetired
        | PoolError::Unavailable => ConversationOperationFailureKind::Unavailable,
    };
    failure(
        kind,
        ConversationOperationFailureStage::Validation,
        ProviderOperationEffect::None,
        &error.to_string(),
        operation.clone(),
        target,
    )
}
