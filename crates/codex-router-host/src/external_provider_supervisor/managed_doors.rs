//! Wires an endpoint of managed accounts to its `ManagedWorkerPool`: how a worker door is
//! composed, attached, watched and stopped. The pool decides everything else.
#[path = "older_antigravity_sessions.rs"]
pub(super) mod older_antigravity_sessions;
#[path = "older_session_worker.rs"]
pub(super) mod older_session_worker;
#[path = "older_sessions.rs"]
pub(super) mod older_sessions;
use super::{ConnectionShutdown, ExternalProviderBinding, ManagedDoorSaves, RuntimeBinding};
use collaboration_protocol::{ProviderBindingIdentity, SessionRef};
use futures_util::future::BoxFuture;
use older_sessions::{OlderSessions, OlderSessionsBoot};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, DoorEpoch, SessionLoadFences,
};
use switchboard_account_controller::{
    CreateTicket, ManagedAccounts, ManagedWorkerPool, PendingSessionReservation as Pending,
    ReservationGuard, SpawnFuture, StartAttemptError, StartedWorker, WorkerDoor, WorkerGone,
    WorkerPoolError, WorkerSpawner, WorkerStopper,
};
use switchboard_harness_controller::external_provider_supervisor::account_doors::{
    DoorBuilder, EndpointAttachments, apply_attachments_to_door,
};
use tokio_util::{
    sync::{CancellationToken, DropGuard},
    task::TaskTracker,
};

#[derive(Clone)]
pub(crate) struct ManagedDoor(pub(super) Arc<RuntimeBinding>, pub(super) AccountProfileId);
impl WorkerDoor for ManagedDoor {
    type Attachments = EndpointAttachments;
    fn is_live(&self) -> bool {
        !self.0.retirement.is_cancelled()
    }
    fn busy_session(&self) -> Option<String> {
        self.0.owners.busy_session()
    }
    fn apply_attachments(&self, attachments: &EndpointAttachments) {
        apply_attachments_to_door(attachments, &self.0);
    }
}
pub(super) type ManagedCreateTicket = CreateTicket<ManagedDoor, Pending, ReservationGuard>;

/// One attempt to start an account's worker, confirmed ready on its epoch.
pub(crate) type WorkerStartFuture<'a> =
    BoxFuture<'a, Result<(ExternalProviderBinding, DoorEpoch), StartAttemptError<WorkerPoolError>>>;

/// Starts the program of one account and confirms it ready on its epoch.
pub(crate) trait ManagedWorkerStarter: Send + Sync {
    /// Once `stopping` is cancelled the start ends, and its program is gone by then.
    fn start_worker(
        &self,
        profile: AccountProfileId,
        identity: ProviderBindingIdentity,
        stopping: CancellationToken,
    ) -> WorkerStartFuture<'_>;
}

/// What an endpoint of managed accounts is made of. It starts with no worker.
#[derive(Clone)]
pub(crate) struct ManagedEndpointBoot {
    pub(crate) harness: AccountHarnessKind,
    pub(crate) older: OlderSessionsBoot,
    pub(crate) clock: Arc<dyn router_clock::RuntimeClock>,
    pub(crate) accounts: Arc<dyn ManagedAccounts<Pending = Pending, Guard = ReservationGuard>>,
    pub(crate) fences: Arc<dyn SessionLoadFences>,
    /// Only Claude attaches workspace plugins to a session.
    pub(crate) plugins: Option<crate::claude_workspace_plugins::ClaudeWorkspacePlugins>,
    pub(crate) starter: Arc<dyn ManagedWorkerStarter>,
    pub(crate) machine: workspace_ids::MachineId,
    /// Where the accounts find this endpoint to change a login. Held weakly there.
    pub(crate) login_changes: crate::managed_login_change::LoginChangeSlot,
    /// Cancelled once every worker has stopped, or the endpoint gave up on them.
    pub(crate) retired: CancellationToken,
}

pub(super) struct ManagedEndpointTopology {
    pub(super) pool: Arc<ManagedWorkerPool<ManagedDoor, Pending, ReservationGuard>>,
    pub(super) older: OlderSessions,
    boot: ManagedEndpointBoot,
    /// One task per worker: reports its exit, then stops what is left of it.
    exits: TaskTracker,
    /// Cancelled when the endpoint stops: a start that is running ends with its program.
    stopping: CancellationToken,
    saves: Arc<ManagedDoorSaves>,
    join_failed: Arc<AtomicBool>,
    /// An endpoint let go of without a shutdown still says it is gone.
    _retired: DropGuard,
}
impl ManagedEndpointTopology {
    pub(super) fn new(
        boot: ManagedEndpointBoot,
        approvals: super::harness_connection::ApprovalInstaller,
        store: Arc<dyn super::SessionStore>,
        saves: Arc<ManagedDoorSaves>,
    ) -> Arc<Self> {
        let join_failed = Arc::new(AtomicBool::new(false));
        let topology = Arc::new(Self {
            older: OlderSessions::new(&boot, approvals, store, saves.clone(), join_failed.clone()),
            pool: Arc::new(ManagedWorkerPool::new(
                boot.harness,
                boot.clock.clone(),
                boot.accounts.clone(),
                boot.fences.clone(),
            )),
            _retired: boot.retired.clone().drop_guard(),
            boot,
            exits: TaskTracker::new(),
            stopping: CancellationToken::new(),
            saves,
            join_failed,
        });
        topology.boot.login_changes.install(&topology);
        topology
    }
    pub(super) fn harness(&self) -> AccountHarnessKind {
        self.boot.harness
    }
    pub(super) fn session(
        &self,
        target: &SessionRef,
    ) -> Result<workspace_ids::SessionRef, WorkerPoolError> {
        self.session_named(&String::from(target.session_id.clone()))
    }
    pub(super) fn session_named(
        &self,
        name: &str,
    ) -> Result<workspace_ids::SessionRef, WorkerPoolError> {
        Ok(workspace_ids::SessionRef {
            machine_id: self.boot.machine.clone(),
            session_id: name
                .parse()
                .map_err(|_| WorkerPoolError::NotLoaded(self.boot.harness))?,
        })
    }
    pub(super) fn door_for(&self, target: &SessionRef) -> Option<Arc<RuntimeBinding>> {
        if let Some(door) = self.older.door_for(target) {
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
                && let Some((ManagedDoor(door, _), gone)) =
                    topology.pool.on_worker_exited(id, epoch)
            {
                topology
                    .saves
                    .retire(door, &topology.join_failed, || gone.report())
                    .await;
            }
        });
    }
    pub(super) async fn finish_agent_work(&self) -> ConnectionShutdown {
        // Also when the caller stops waiting: whoever awaits the retirement goes on.
        let _retired = self.boot.retired.clone().drop_guard();
        for ManagedDoor(door, _) in self.pool.close() {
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

impl crate::managed_login_change::ChangeLogin for ManagedEndpointTopology {
    fn change_login<'a>(
        &'a self,
        profile: AccountProfileId,
        change: BoxFuture<'a, ()>,
    ) -> BoxFuture<'a, Result<(), WorkerPoolError>> {
        let harness = self.boot.harness.display_name();
        let waiting = move |session: &str| {
            tracing::info!(harness, session, "a sign-in waits for running work");
        };
        Box::pin(self.pool.change_login(profile, self, waiting, change))
    }
}

impl WorkerStopper<ManagedDoor> for ManagedEndpointTopology {
    /// In a task of the endpoint, which waits for it when it stops itself.
    fn stop(&self, ManagedDoor(door, _): ManagedDoor, gone: WorkerGone) {
        let (saves, join_failed) = (self.saves.clone(), self.join_failed.clone());
        self.exits.spawn(async move {
            saves.retire(door, &join_failed, || gone.report()).await;
        });
    }
}

/// Starts workers with the supervisor's stores and the endpoint's shared identity.
pub(super) struct ManagedSpawner {
    pub(super) builder: DoorBuilder,
    pub(super) approvals: super::harness_connection::ApprovalInstaller,
    pub(super) topology: Arc<ManagedEndpointTopology>,
}
impl WorkerSpawner<ManagedDoor> for ManagedSpawner {
    fn spawn_worker(&self, profile: AccountProfileId) -> SpawnFuture<'_, ManagedDoor> {
        Box::pin(async move {
            let topology = &self.topology;
            let identity = self.builder.identity.clone();
            let stopping = topology.stopping.child_token();
            let start = topology
                .boot
                .starter
                .start_worker(profile, identity, stopping.clone());
            tokio::pin!(start);
            let started = tokio::select! {
                biased;
                started = &mut start => started,
                _signs_in_or_stops = topology.pool.until_start_is_unwanted(profile) => {
                    stopping.cancel();
                    start.await
                }
            };
            if topology.stopping.is_cancelled() && started.is_err() {
                let stopped = WorkerPoolError::ShuttingDown(topology.boot.harness);
                return Err(StartAttemptError::Refused(stopped));
            }
            let (binding, epoch) = started?;
            let door = self
                .builder
                .build(binding.into_controller(self.approvals.clone(), None));
            topology.saves.register(&door);
            if let Some(plugins) = &topology.boot.plugins {
                door.owners
                    .install_workspace_plugins(Arc::new(plugins.clone()));
            }
            topology.watch(door.retirement.clone(), profile, epoch);
            Ok(StartedWorker {
                door: ManagedDoor(door, profile),
                epoch,
            })
        })
    }
    fn discard(&self, door: ManagedDoor, gone: WorkerGone) {
        self.topology.stop(door, gone);
    }
}
