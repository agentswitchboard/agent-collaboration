//! Wires a managed Claude endpoint to its `ManagedWorkerPool`: how a worker door is
//! composed, attached, watched and stopped. The pool decides everything else.
#[path = "older_session_worker.rs"]
mod older_session_worker;
use super::{ConnectionShutdown, ExternalProviderBinding, ManagedDoorSaves, RuntimeBinding};
use collaboration_protocol::{ProviderBindingIdentity, SessionRef};
use older_session_worker::OlderSessionWorker;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, DoorEpoch, SessionLoadFences,
};
use switchboard_account_controller::{
    CreateTicket, ManagedAccounts, ManagedWorkerPool, PendingSessionReservation as Pending,
    ReservationGuard, SpawnFuture, StartAttemptError, StartedWorker, WorkerDoor, WorkerPoolError,
    WorkerSpawner,
};
use switchboard_harness_controller::external_provider_supervisor::account_doors::{
    DoorBuilder, EndpointAttachments, apply_attachments_to_door,
};
use tokio_util::{
    sync::{CancellationToken, DropGuard},
    task::TaskTracker,
};

#[derive(Clone)]
pub(crate) struct ClaudeDoor(pub(super) Arc<RuntimeBinding>, pub(super) AccountProfileId);
impl WorkerDoor for ClaudeDoor {
    type Attachments = EndpointAttachments;
    fn is_live(&self) -> bool {
        !self.0.retirement.is_cancelled()
    }
    fn apply_attachments(&self, attachments: &EndpointAttachments) {
        apply_attachments_to_door(attachments, &self.0);
    }
}
pub(super) type ClaudeCreate = CreateTicket<ClaudeDoor, Pending, ReservationGuard>;

/// One attempt to start an account's worker, confirmed ready on its epoch.
pub(crate) type WorkerStartFuture<'a> = futures_util::future::BoxFuture<
    'a,
    Result<(ExternalProviderBinding, DoorEpoch), StartAttemptError<WorkerPoolError>>,
>;

/// Starts a Claude process for one profile and confirms it ready on its epoch.
pub(crate) trait ClaudeWorkerStarter: Send + Sync {
    fn start_worker(
        &self,
        profile: AccountProfileId,
        identity: ProviderBindingIdentity,
    ) -> WorkerStartFuture<'_>;
}

/// The endpoint's boot worker, already confirmed, and what the rest are run with.
#[derive(Clone)]
pub(crate) struct ClaudeManagedBoot {
    pub(crate) older: Result<older_session_worker::OlderStart, String>,
    pub(crate) clock: Arc<dyn router_clock::RuntimeClock>,
    pub(crate) accounts: Arc<dyn ManagedAccounts<Pending = Pending, Guard = ReservationGuard>>,
    pub(crate) fences: Arc<dyn SessionLoadFences>,
    pub(crate) plugins: crate::claude_workspace_plugins::ClaudeWorkspacePlugins,
    pub(crate) starter: Arc<dyn ClaudeWorkerStarter>,
    pub(crate) machine: workspace_ids::MachineId,
    pub(crate) profile: AccountProfileId,
    pub(crate) epoch: DoorEpoch,
    /// Cancelled once every worker has stopped, or the endpoint gave up on them.
    pub(crate) retired: CancellationToken,
}

pub(super) struct ClaudeManagedTopology {
    pub(super) pool: Arc<ManagedWorkerPool<ClaudeDoor, Pending, ReservationGuard>>,
    pub(super) older: Arc<OlderSessionWorker>,
    boot: ClaudeManagedBoot,
    /// One task per worker: reports its exit, then stops what is left of it.
    exits: TaskTracker,
    /// Cancelled when the endpoint stops, so that a start that is running does not hold
    /// up the stop. Its program ends with its own handshake or with the Host.
    stopping: CancellationToken,
    saves: Arc<ManagedDoorSaves>,
    join_failed: Arc<AtomicBool>,
    /// An endpoint let go of without a shutdown still says it is gone.
    _retired: DropGuard,
}
impl ClaudeManagedTopology {
    pub(super) fn new(
        boot: &ClaudeManagedBoot,
        door: Arc<RuntimeBinding>,
        saves: Arc<ManagedDoorSaves>,
    ) -> Arc<Self> {
        saves.register(&door);
        door.owners
            .install_workspace_plugins(Arc::new(boot.plugins.clone()));
        let retirement = door.retirement.clone();
        let worker = StartedWorker {
            door: ClaudeDoor(door, boot.profile),
            epoch: boot.epoch,
        };
        let pool = Arc::new(ManagedWorkerPool::new(
            AccountHarnessKind::Claude,
            boot.clock.clone(),
            boot.accounts.clone(),
            boot.fences.clone(),
        ));
        pool.adopt_started(boot.profile, worker);
        let join_failed = Arc::new(AtomicBool::new(false));
        let topology = Arc::new(Self {
            older: OlderSessionWorker::new(
                boot.older.clone(),
                boot.clock.clone(),
                saves.clone(),
                join_failed.clone(),
            ),
            pool,
            stopping: CancellationToken::new(),
            boot: boot.clone(),
            exits: TaskTracker::new(),
            saves,
            join_failed,
            _retired: boot.retired.clone().drop_guard(),
        });
        topology.watch(retirement, boot.profile, boot.epoch);
        topology
    }
    pub(super) fn session(
        &self,
        target: &SessionRef,
    ) -> Result<workspace_ids::SessionRef, WorkerPoolError> {
        Ok(workspace_ids::SessionRef {
            machine_id: self.boot.machine.clone(),
            session_id: String::from(target.session_id.clone())
                .parse()
                .map_err(|_| WorkerPoolError::NotLoaded(AccountHarnessKind::Claude))?,
        })
    }
    pub(super) fn door_for(&self, target: &SessionRef) -> Option<Arc<RuntimeBinding>> {
        if let Some(door) = self
            .older
            .door_for(&String::from(target.session_id.clone()))
        {
            return Some(door);
        }
        let door = self.pool.door_for(&self.session(target).ok()?)?;
        Some(door.0)
    }
    fn watch(self: &Arc<Self>, exited: CancellationToken, id: AccountProfileId, epoch: DoorEpoch) {
        let topology = Arc::downgrade(self);
        self.exits.spawn(async move {
            exited.cancelled().await;
            if let Some(topology) = topology.upgrade()
                && let Some(door) = topology.pool.on_worker_exited(id, epoch)
            {
                topology.stop(door).await;
            }
        });
    }
    async fn stop(&self, ClaudeDoor(door, _): ClaudeDoor) {
        self.saves.retire(door, &self.join_failed).await;
    }
    pub(super) async fn finish_agent_work(&self) -> ConnectionShutdown {
        // Also when the caller stops waiting: whoever awaits the retirement goes on.
        let _retired = self.boot.retired.clone().drop_guard();
        for ClaudeDoor(door, _) in self.pool.close() {
            door.retirement.cancel();
        }
        self.stopping.cancel();
        self.pool.finish_starts().await;
        self.older.shutdown().await;
        self.exits.close();
        self.exits.wait().await;
        if self.join_failed.load(Ordering::Acquire) {
            ConnectionShutdown::OwnerFailedToJoin
        } else {
            ConnectionShutdown::Stopped
        }
    }
}

/// Starts workers with the supervisor's stores and the endpoint's shared identity.
pub(super) struct ClaudeSpawner {
    pub(super) builder: DoorBuilder,
    pub(super) approvals: super::harness_connection::ApprovalInstaller,
    pub(super) topology: Arc<ClaudeManagedTopology>,
}
impl WorkerSpawner<ClaudeDoor> for ClaudeSpawner {
    fn spawn_worker(&self, profile: AccountProfileId) -> SpawnFuture<'_, ClaudeDoor> {
        Box::pin(async move {
            let identity = self.builder.identity.clone();
            let starting = self.topology.boot.starter.start_worker(profile, identity);
            let (binding, epoch) = tokio::select! {
                biased;
                () = self.topology.stopping.cancelled() => {
                    let stopped = WorkerPoolError::ShuttingDown(AccountHarnessKind::Claude);
                    return Err(StartAttemptError::Refused(stopped));
                }
                started = starting => started?,
            };
            let door = self
                .builder
                .build(binding.into_controller(self.approvals.clone(), None));
            self.topology.saves.register(&door);
            door.owners
                .install_workspace_plugins(Arc::new(self.topology.boot.plugins.clone()));
            self.topology.watch(door.retirement.clone(), profile, epoch);
            let door = ClaudeDoor(door, profile);
            Ok(StartedWorker { door, epoch })
        })
    }
    fn discard(&self, door: ClaudeDoor) {
        let topology = self.topology.clone();
        self.topology
            .exits
            .spawn(async move { topology.stop(door).await });
    }
}
