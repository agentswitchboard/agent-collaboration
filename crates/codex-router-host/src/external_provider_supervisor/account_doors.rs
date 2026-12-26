use super::ManagedDoorSaves;
use super::claude_managed_doors::{ClaudeManagedTopology, ClaudeSpawner};
use super::harness_connection::{AccountDoorStarter, ApprovalInstaller, ProfileLaunch};
use super::{
    ConnectionShutdown, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, OperationId, ProviderOperationEffect, RuntimeBinding,
    SessionRef, failure,
};
use codex_router_antigravity_pool::{
    AccountSlotTable, AntigravityAccountPool, DispatchLease, DoorEpoch, ModelFamily, PoolError,
};
use futures_util::future::BoxFuture;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use switchboard_account_contracts::{AccountHarnessKind, AccountProfileId};
use switchboard_account_controller::WorkerPoolError;
use switchboard_harness_controller::external_provider_supervisor::account_doors::{
    self as ports, CreateSeat, Door, DoorBuilder, DoorProfile, DoorResult, EndpointAttachments,
    EndpointDoorPoolPort, EndpointPromptFence, apply_attachments_to_door,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

pub(super) type DoorTable = AccountSlotTable<RuntimeBinding, EndpointAttachments>;
pub(super) struct ManagedDoors {
    topology: EndpointTopology,
    saves: Arc<ManagedDoorSaves>,
    approvals: ApprovalInstaller,
    store: Arc<dyn super::SessionStore>,
}
enum EndpointTopology {
    MultiAccount {
        pool: Arc<AntigravityAccountPool>,
        starter: Arc<dyn AccountDoorStarter>,
        table: Arc<DoorTable>,
        join_failed: Arc<AtomicBool>,
        exit_watchers: TaskTracker,
    },
    ClaudeManaged(Arc<ClaudeManagedTopology>),
}

impl ManagedDoors {
    pub(super) fn new(
        door: Door,
        launch: Option<ProfileLaunch>,
        claude: Option<super::ClaudeManagedBoot>,
        approvals: ApprovalInstaller,
        store: Arc<dyn super::SessionStore>,
    ) -> Result<Self, &'static str> {
        let saves = Arc::new(ManagedDoorSaves::default());
        let topology = if let Some(profile) = &launch {
            let join_failed = Arc::new(AtomicBool::new(false));
            let failed = join_failed.clone();
            let saves = saves.clone();
            let table = Arc::new(DoorTable::new(
                profile.pool.clone(),
                EndpointAttachments::default(),
                apply_attachments_to_door,
                move |door| {
                    let failed = failed.clone();
                    let saves = saves.clone();
                    async move {
                        saves.retire(door, &failed).await;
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
        } else if let Some(boot) = &claude {
            EndpointTopology::ClaudeManaged(ClaudeManagedTopology::new(
                boot,
                door.clone(),
                saves.clone(),
            ))
        } else {
            return Err("expected a managed endpoint");
        };
        let pool = Self {
            topology,
            saves,
            approvals,
            store,
        };
        if let Some(profile) = launch {
            pool.install_boot(door, &profile)?;
        }
        Ok(pool)
    }
    pub(super) fn install_boot(
        &self,
        door: Door,
        profile: &ProfileLaunch,
    ) -> Result<(), &'static str> {
        let EndpointTopology::MultiAccount {
            pool,
            table,
            exit_watchers,
            ..
        } = &self.topology
        else {
            return Err("external provider endpoint binding must be unique");
        };
        if !Arc::ptr_eq(&profile.pool, pool) {
            return Err("account does not belong to this provider endpoint");
        }
        let id = profile.id;
        let epoch = table
            .install_boot(id, profile.revision, door.clone())
            .map_err(|_| "invalid account slot")?;
        self.saves.register(&door);
        watch_door_exit(
            exit_watchers,
            Arc::downgrade(table),
            id,
            epoch,
            door.retirement.clone(),
        );
        Ok(())
    }
    pub(super) fn pool(&self) -> Option<&Arc<AntigravityAccountPool>> {
        match &self.topology {
            EndpointTopology::ClaudeManaged(_) => None,
            EndpointTopology::MultiAccount { pool, .. } => Some(pool),
        }
    }
    pub(super) fn table(&self) -> Option<&Arc<DoorTable>> {
        match &self.topology {
            EndpointTopology::ClaudeManaged(_) => None,
            EndpointTopology::MultiAccount { table, .. } => Some(table),
        }
    }
    /// The managed Claude topology, when this endpoint runs sessions under accounts.
    pub(super) fn claude(&self) -> Option<&Arc<ClaudeManagedTopology>> {
        match &self.topology {
            EndpointTopology::ClaudeManaged(topology) => Some(topology),
            EndpointTopology::MultiAccount { .. } => None,
        }
    }
    pub(super) fn is_active(&self) -> bool {
        match &self.topology {
            EndpointTopology::MultiAccount { pool, .. } => !pool.is_endpoint_retired(),
            EndpointTopology::ClaudeManaged(topology) => topology.pool.is_open(),
        }
    }
    pub(super) fn live_doors(&self) -> Vec<Arc<RuntimeBinding>> {
        let mut doors = match &self.topology {
            EndpointTopology::MultiAccount { table, .. } => table.live_doors(),
            EndpointTopology::ClaudeManaged(topology) => {
                let doors = topology.pool.live_doors();
                doors
                    .into_iter()
                    .map(|door| door.0)
                    .chain(topology.older.live())
                    .collect()
            }
        };
        doors.retain(|d| !d.retirement.is_cancelled());
        doors
    }
    pub(super) fn install_attachment(&self, record: impl FnOnce(&mut EndpointAttachments)) {
        match &self.topology {
            EndpointTopology::MultiAccount { table, .. } => table.install_attachment(record),
            EndpointTopology::ClaudeManaged(topology) => {
                topology.pool.install_attachment(|hooks| {
                    record(hooks);
                    topology.older.install(hooks);
                })
            }
        }
    }
    fn with_hooks<T>(&self, read: impl FnOnce(&EndpointAttachments) -> T) -> T {
        match &self.topology {
            EndpointTopology::MultiAccount { table, .. } => table.with_hooks(read),
            EndpointTopology::ClaudeManaged(topology) => topology.pool.with_attachments(read),
        }
    }
    async fn finish_agent_work(&self) -> ConnectionShutdown {
        self.saves.begin_endpoint_stop();
        match &self.topology {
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
            EndpointTopology::ClaudeManaged(topology) => topology.finish_agent_work().await,
        }
    }

    async fn ensure_session_pin(&self, target: &SessionRef) -> Result<Option<Uuid>, PoolError> {
        let Some(pool) = self.pool() else {
            return Ok(None);
        };
        let session = String::from(target.session_id.clone());
        if let Ok(id) = pool.pin(&session) {
            return Ok(Some(id));
        }
        let id = self
            .store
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

impl ManagedDoors {
    fn pin(&self, target: &SessionRef) -> Option<Uuid> {
        self.pool()?
            .pin(&String::from(target.session_id.clone()))
            .ok()
    }
    async fn account_door(
        &self,
        builder: DoorBuilder,
        id: Uuid,
        lease: &DispatchLease,
    ) -> Result<Door, PoolError> {
        let EndpointTopology::MultiAccount {
            pool,
            table,
            starter,
            exit_watchers,
            ..
        } = &self.topology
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
        let identity = builder.identity.clone();
        let approvals = self.approvals.clone();
        let saves = self.saves.clone();
        table
            .ensure_door_for_revision(id, lease, move |epoch| async move {
                let started = profile.starter.start_account_door(id, epoch).await?;
                let mut binding = started(identity);
                watch_door_exit(&watchers, weak, id, epoch, binding.retirement.clone());
                binding.profile = Some(profile);
                let door = builder.build(binding.into_controller(approvals, None));
                saves.register(&door);
                Ok(door)
            })
            .await
    }
}

impl EndpointDoorPoolPort for ManagedDoors {
    fn is_active(&self) -> bool {
        self.is_active()
    }
    fn retired_message(&self) -> String {
        if self.pool().is_some() {
            PoolError::EndpointRetired.to_string()
        } else {
            "external provider binding is retired".to_owned()
        }
    }
    fn live_doors(&self) -> Vec<Door> {
        self.live_doors()
    }
    fn for_session(&self, target: &SessionRef) -> Option<Door> {
        if let Some(pool) = self.claude() {
            return pool.door_for(target);
        }
        self.table()?.get(self.pin(target)?)
    }
    fn pin(&self, target: &SessionRef) -> Option<Uuid> {
        self.pin(target)
    }
    fn install_attachment(&self, record: Box<dyn FnOnce(&mut EndpointAttachments) + '_>) {
        self.install_attachment(record)
    }
    fn attachments(&self) -> EndpointAttachments {
        self.with_hooks(Clone::clone)
    }
    fn finish_agent_work(&self) -> BoxFuture<'_, ConnectionShutdown> {
        Box::pin(self.finish_agent_work())
    }
    fn finish_saves<'a>(&'a self, stop_now: &'a CancellationToken) -> BoxFuture<'a, ()> {
        Box::pin(self.saves.finish_saves(stop_now))
    }
    fn select<'a>(
        &'a self,
        builder: DoorBuilder,
        model: Option<&'a str>,
        operation: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<CreateSeat<'a>>> {
        Box::pin(async move {
            if let Some(pool) = self.pool() {
                let guard = pool
                    .select_and_reserve(ModelFamily::for_model(model))
                    .await
                    .map_err(|e| pool_failure(e, operation, None))?;
                let reserved = Arc::new(crate::session_authority_adapters::PoolReservation(guard));
                let pending = reserved.clone();
                let operation = operation.clone();
                Ok(CreateSeat::Reserved {
                    reservation: reserved,
                    start: Box::pin(async move {
                        self.account_door(builder, pending.0.id(), &pending.0.lease)
                            .await
                            .map_err(|e| pool_failure(e, &operation, None))
                    }),
                })
            } else {
                let topology = self
                    .claude()
                    .ok_or_else(|| super::unavailable_failure(operation.clone(), None))?;
                let spawner = Arc::new(ClaudeSpawner {
                    builder,
                    topology: topology.clone(),
                    approvals: self.approvals.clone(),
                });
                let refusal = |error: WorkerPoolError| {
                    failure(
                        ConversationOperationFailureKind::Unavailable,
                        ConversationOperationFailureStage::Validation,
                        ProviderOperationEffect::None,
                        &error.to_string(),
                        operation.clone(),
                        None,
                    )
                };
                let chosen = topology
                    .pool
                    .begin_create(model, spawner)
                    .await
                    .map_err(refusal)?;
                let profile = chosen
                    .profile()
                    .as_uuid()
                    .try_into()
                    .map_err(|_| super::unavailable_failure(operation.clone(), None))?;
                Ok(CreateSeat::Selected {
                    profile,
                    start: Box::pin(async move {
                        let (door, ticket) = chosen.on_worker().await.map_err(refusal)?;
                        let ticket: Box<dyn ports::CreateSeatTicket> =
                            Box::new(super::claude_create_settlement::ManagedCreate {
                                store: self.store.clone(),
                                topology: topology.clone(),
                                ticket,
                            });
                        Ok((door.0, ticket))
                    }),
                })
            }
        })
    }
    fn passive<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> BoxFuture<'a, Option<(Door, Option<ports::DispatchLease>)>> {
        Box::pin(async move {
            if let Some(claude) = self.claude() {
                return claude.door_for(target).map(|door| (door, None));
            }
            let id = self.pin(target)?;
            let table = self.table()?;
            let (revision, epoch, _) = table.passive_live_door(id)?;
            let lease = self
                .pool()?
                .try_live_dispatch_lease(id, revision)
                .await
                .ok()?;
            let (current, active, door) = table.passive_live_door(id)?;
            (epoch == active && current == revision && !door.retirement.is_cancelled()).then_some((
                door,
                Some(Box::new(Lease { _lease: lease }) as ports::DispatchLease),
            ))
        })
    }
    fn ensure_session_pin<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> BoxFuture<'a, Result<Option<Uuid>, String>> {
        Box::pin(async move {
            self.ensure_session_pin(target)
                .await
                .map_err(|e| e.to_string())
        })
    }
    fn hydrate<'a>(
        &'a self,
        target: &'a SessionRef,
        op: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<()>> {
        Box::pin(async move {
            if let Some(pool) = self.claude() {
                return pool.door_for(target).map(|_| ()).ok_or_else(|| {
                    claude_failure(
                        &WorkerPoolError::NotLoaded(AccountHarnessKind::Claude),
                        op,
                        target,
                    )
                });
            }
            self.ensure_session_pin(target)
                .await
                .map(|_| ())
                .map_err(|e| pool_failure(e, op, Some(target.clone())))
        })
    }
    fn dispatch<'a>(
        &'a self,
        builder: DoorBuilder,
        target: &'a SessionRef,
        operation: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<Option<ports::DispatchLease>>> {
        Box::pin(async move {
            if let Some(claude) = self.claude() {
                if let Some(admission) = claude
                    .older
                    .dispatch(&String::from(target.session_id.clone()))
                {
                    return admission
                        .map(|()| None)
                        .map_err(|error| older_failure(error.to_string(), operation, target));
                }
                let refusal = |error| claude_failure(&error, operation, target);
                let session = claude.session(target).map_err(refusal)?;
                let model = if let Some(owner) = self
                    .for_session(target)
                    .and_then(|d| d.owners.existing(target))
                {
                    owner
                        .catalog()
                        .await
                        .and_then(|catalog| catalog.effective_settings().model)
                } else {
                    None
                };
                claude
                    .pool
                    .admit_dispatch(
                        &session,
                        claude_account_adapter::live_model_limit(model.as_deref()),
                    )
                    .await
                    .map_err(refusal)?;
                return Ok(None);
            }
            let refusal = |error| pool_failure(error, operation, Some(target.clone()));
            let Some(id) = self.ensure_session_pin(target).await.map_err(refusal)? else {
                return Ok(None);
            };
            let pool = self.pool().ok_or_else(|| refusal(PoolError::Unavailable))?;
            let session = String::from(target.session_id.clone());
            if pool.is_endpoint_retired() {
                return Err(refusal(PoolError::EndpointRetired));
            }
            let lease = pool.dispatch_lease(id).await.map_err(refusal)?;
            let door = self
                .account_door(builder, id, &lease)
                .await
                .map_err(refusal)?;
            if door.retirement.is_cancelled() {
                let account = pool.account(id).map_err(refusal)?;
                return Err(refusal(PoolError::RuntimeRetired(
                    account.label.as_str().to_owned(),
                )));
            }
            if let Some(owner) = self
                .for_session(target)
                .and_then(|d| d.owners.existing(target))
                && let Some(catalog) = owner.catalog().await
                && let Some(model) = catalog.effective_settings().model
            {
                pool.set_session_family(session, ModelFamily::for_model(Some(&model)));
            }
            Ok(Some(
                Box::new(Lease { _lease: lease }) as ports::DispatchLease
            ))
        })
    }
    fn load<'a>(
        &'a self,
        builder: DoorBuilder,
        target: &'a SessionRef,
        operation: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<(Option<ports::DispatchLease>, Option<ports::LoadTicket>)>> {
        Box::pin(async move {
            let Some(topology) = self.claude() else {
                return Ok((self.dispatch(builder, target, operation).await?, None));
            };
            use switchboard_session_store_contracts::SavedSessionPath;
            let path = self
                .store
                .lock()
                .await
                .saved_session_path(target)
                .await
                .map_err(|_| super::unavailable_failure(operation.clone(), Some(target.clone())))?;
            let profile = match path {
                None => {
                    return Err(failure(
                        ConversationOperationFailureKind::NotFound,
                        ConversationOperationFailureStage::Validation,
                        ProviderOperationEffect::None,
                        "Unknown Claude session",
                        operation.clone(),
                        Some(target.clone()),
                    ));
                }
                Some(SavedSessionPath::BeforeAccounts) => {
                    return topology
                        .older
                        .load(
                            &String::from(target.session_id.clone()),
                            &builder,
                            self.approvals.clone(),
                        )
                        .await
                        .map(|ticket| (None, ticket))
                        .map_err(|error| older_failure(error.to_string(), operation, target));
                }
                // The account pool enforces its durable pin and account eligibility.
                Some(SavedSessionPath::Account(recorded)) => {
                    AccountProfileId::from_uuid(recorded.as_uuid()).map_err(|_| {
                        super::unavailable_failure(operation.clone(), Some(target.clone()))
                    })?
                }
            };
            let refusal = |error| claude_failure(&error, operation, target);
            let session = topology.session(target).map_err(refusal)?;
            let spawner = Arc::new(ClaudeSpawner {
                builder,
                topology: topology.clone(),
                approvals: self.approvals.clone(),
            });
            let ticket = topology
                .pool
                .begin_load(&session, spawner)
                .await
                .map_err(refusal)?;
            if !topology
                .pool
                .door_for(&session)
                .is_some_and(|door| door.1 == profile)
            {
                return Err(super::unavailable_failure(
                    operation.clone(),
                    Some(target.clone()),
                ));
            }
            Ok((
                None,
                ticket.map(|ticket| {
                    Box::new(move || ticket.confirm().map_err(|e| e.to_string()))
                        as ports::LoadTicket
                }),
            ))
        })
    }
    fn on_session_closed(&self, target: &SessionRef) {
        if let Some(claude) = self.claude()
            && !claude
                .older
                .close_session(&String::from(target.session_id.clone()))
            && let Ok(session) = claude.session(target)
        {
            claude.pool.close_session(&session);
        }
    }
}
pub(crate) struct Lease {
    pub(crate) _lease: DispatchLease,
}
impl ports::DispatchLeaseHandle for Lease {}
impl DoorProfile for ProfileLaunch {
    fn unavailable(
        &self,
        target: &SessionRef,
        operation: &OperationId,
    ) -> ConversationOperationFailure {
        pool_failure(PoolError::Unavailable, operation, Some(target.clone()))
    }
    fn take_detail(&self, id: Uuid) -> Option<String> {
        self.pool.take_detail(id)
    }
    fn record_family(&self, session: String, model: Option<&str>) {
        self.pool
            .set_session_family(session, ModelFamily::for_model(model));
    }
    fn restored(&self, session: String, model: Option<&str>) {
        self.pool.record_live(self.id, session.clone());
        self.record_family(session, model);
    }
    fn retire(&self, session: &str) {
        self.pool.retire_session(session);
    }
    fn prompt_fence(
        &self,
        session: &str,
        existing: bool,
        now: chrono::DateTime<chrono::Utc>,
        target: &SessionRef,
        operation: &OperationId,
    ) -> DoorResult<EndpointPromptFence> {
        match self.pool.prompt_fence_action(self.id, session, existing) {
            codex_router_antigravity_pool::PromptFenceAction::UseActive => {
                Ok(EndpointPromptFence::UseActive)
            }
            codex_router_antigravity_pool::PromptFenceAction::RestorePinned => {
                codex_router_state::antigravity_accounts::new_identity(now)
                    .map(EndpointPromptFence::RestorePinned)
                    .map_err(|_| self.unavailable(target, operation))
            }
        }
    }
    fn confirm_restore(
        &self,
        reply: Option<&provider_session_machines::session_owner::SessionOwnerReply>,
        target: &SessionRef,
        operation: &OperationId,
    ) -> DoorResult<()> {
        self.pool
            .prompt_restore_decision(reply)
            .map_err(|e| pool_failure(e, operation, Some(target.clone())))
    }
}
fn older_failure(
    reason: String,
    operation: &OperationId,
    target: &SessionRef,
) -> ConversationOperationFailure {
    failure(
        ConversationOperationFailureKind::Unavailable,
        ConversationOperationFailureStage::Validation,
        ProviderOperationEffect::None,
        &reason,
        operation.clone(),
        Some(target.clone()),
    )
}

fn claude_failure(
    error: &WorkerPoolError,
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
