//! Wires a managed Claude endpoint to its `ClaudeManagedPool`: how a worker door is
//! composed, attached, watched and stopped. The pool decides everything else.
use super::{
    ConnectionShutdown, ExternalProviderBinding, RuntimeBinding, SupervisorInner,
    account_doors::{EndpointAttachments, EndpointEntry, apply_attachments_to_door, compose_door},
};
use claude_account_adapter::{
    ClaudeCreateTicket, ClaudeLoadTicket, ClaudeManagedAccounts, ClaudeManagedPool,
    ClaudePoolError, ClaudePoolFuture, ClaudeSessionFences, ClaudeWorkerDoor, ClaudeWorkerSpawner,
    StartedClaudeWorker,
};
use collaboration_protocol::{ProviderBindingIdentity, SessionRef};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch};
use switchboard_account_controller::{PendingSessionReservation as Pending, ReservationGuard};
use tokio_util::{
    sync::{CancellationToken, DropGuard},
    task::TaskTracker,
};

#[derive(Clone)]
pub(crate) struct ClaudeDoor(pub(super) Arc<RuntimeBinding>);
impl ClaudeWorkerDoor for ClaudeDoor {
    type Attachments = EndpointAttachments;
    fn is_live(&self) -> bool {
        !self.0.retirement.is_cancelled()
    }
    fn apply_attachments(&self, attachments: &EndpointAttachments) {
        apply_attachments_to_door(attachments, &self.0);
    }
}
pub(super) type ClaudeCreate = ClaudeCreateTicket<ClaudeDoor, Pending, ReservationGuard>;
pub(crate) type ClaudeLoad = ClaudeLoadTicket<ClaudeDoor, Pending, ReservationGuard>;

/// Starts a Claude process for one profile and confirms it ready on its epoch.
pub(crate) trait ClaudeWorkerStarter: Send + Sync {
    fn start_worker(
        &self,
        profile: AccountProfileId,
        identity: ProviderBindingIdentity,
    ) -> ClaudePoolFuture<'_, (ExternalProviderBinding, DoorEpoch)>;
}

/// The endpoint's boot worker, already confirmed, and what the rest are run with.
#[derive(Clone)]
pub(crate) struct ClaudeManagedBoot {
    pub(crate) accounts:
        Arc<dyn ClaudeManagedAccounts<Pending = Pending, Guard = ReservationGuard>>,
    pub(crate) fences: Arc<dyn ClaudeSessionFences>,
    pub(crate) plugins: crate::claude_workspace_plugins::ClaudeWorkspacePlugins,
    pub(crate) starter: Arc<dyn ClaudeWorkerStarter>,
    pub(crate) machine: workspace_ids::MachineId,
    pub(crate) profile: AccountProfileId,
    pub(crate) epoch: DoorEpoch,
    /// Cancelled once every worker has stopped, or the endpoint gave up on them.
    pub(crate) retired: CancellationToken,
}

pub(super) struct ClaudeManagedTopology {
    pub(super) pool: Arc<ClaudeManagedPool<ClaudeDoor, Pending, ReservationGuard>>,
    boot: ClaudeManagedBoot,
    /// One task per worker: reports its exit, then stops what is left of it.
    exits: TaskTracker,
    join_failed: AtomicBool,
    /// An endpoint let go of without a shutdown still says it is gone.
    _retired: DropGuard,
}
impl ClaudeManagedTopology {
    pub(super) fn new(boot: &ClaudeManagedBoot, door: Arc<RuntimeBinding>) -> Arc<Self> {
        door.owners.install_workspace_plugins(boot.plugins.clone());
        let retirement = door.retirement.clone();
        let worker = StartedClaudeWorker {
            door: ClaudeDoor(door),
            epoch: boot.epoch,
        };
        let topology = Arc::new(Self {
            pool: Arc::new(ClaudeManagedPool::new(
                boot.accounts.clone(),
                boot.fences.clone(),
                boot.profile,
                worker,
            )),
            boot: boot.clone(),
            exits: TaskTracker::new(),
            join_failed: AtomicBool::new(false),
            _retired: boot.retired.clone().drop_guard(),
        });
        topology.watch(retirement, boot.profile, boot.epoch);
        topology
    }
    pub(super) fn session(
        &self,
        target: &SessionRef,
    ) -> Result<workspace_ids::SessionRef, ClaudePoolError> {
        Ok(workspace_ids::SessionRef {
            machine_id: self.boot.machine.clone(),
            session_id: String::from(target.session_id.clone())
                .parse()
                .map_err(|_| ClaudePoolError::NotLoaded)?,
        })
    }
    pub(super) fn door_for(&self, target: &SessionRef) -> Option<Arc<RuntimeBinding>> {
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
    async fn stop(&self, ClaudeDoor(door): ClaudeDoor) {
        door.retirement.cancel();
        door.owners.shutdown().await;
        if matches!(
            door.connection.shutdown().await,
            ConnectionShutdown::OwnerFailedToJoin
        ) {
            self.join_failed.store(true, Ordering::Release);
        }
    }
    pub(super) async fn shutdown(&self) -> ConnectionShutdown {
        // Also when the caller stops waiting: whoever awaits the retirement goes on.
        let _retired = self.boot.retired.clone().drop_guard();
        for ClaudeDoor(door) in self.pool.close() {
            door.retirement.cancel();
        }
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
pub(super) struct ClaudeSpawner<'a> {
    pub(super) inner: &'a SupervisorInner,
    pub(super) entry: &'a EndpointEntry,
    pub(super) topology: &'a Arc<ClaudeManagedTopology>,
}
impl ClaudeWorkerSpawner<ClaudeDoor> for ClaudeSpawner<'_> {
    fn spawn_worker(
        &self,
        profile: AccountProfileId,
    ) -> ClaudePoolFuture<'_, StartedClaudeWorker<ClaudeDoor>> {
        Box::pin(async move {
            let (inner, entry) = (self.inner, self.entry);
            let identity = entry.identity.clone();
            let starter = &self.topology.boot.starter;
            let (binding, epoch) = starter.start_worker(profile, identity).await?;
            let door = compose_door(
                binding,
                &inner.clock,
                &inner.store,
                &inner.owner_hub,
                &inner.mcp_tokens,
                entry.owner_sequence(),
                entry.requested_modes.clone(),
            );
            door.owners
                .install_workspace_plugins(self.topology.boot.plugins.clone());
            door.owners
                .install_binding_permit(inner.uncertainty.slot(&entry.identity.endpoint));
            self.topology.watch(door.retirement.clone(), profile, epoch);
            let door = ClaudeDoor(door);
            Ok(StartedClaudeWorker { door, epoch })
        })
    }
    fn discard(&self, door: ClaudeDoor) {
        let topology = self.topology.clone();
        self.topology
            .exits
            .spawn(async move { topology.stop(door).await });
    }
}
