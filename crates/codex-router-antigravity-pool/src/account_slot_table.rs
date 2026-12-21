//! Door handles and hook application share one lock. The pool owns slot state.
use super::{
    AccountSlotEffect, AccountSlotEvent, AccountSlotMachine, AccountSlotRefusal,
    AntigravityAccountPool, DispatchLease, DoorEpoch, PoolError, lock,
};
use state_machine_core::TransitionError;
use std::{
    collections::HashMap,
    pin::Pin,
    sync::{Arc, Mutex},
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use tokio_util::task::TaskTracker;
use uuid::Uuid;

type ApplyHooks<D, H> = dyn Fn(&H, &D) + Send + Sync;
type RetirementFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
type RetireDoor<D> = dyn Fn(Arc<D>) -> RetirementFuture + Send + Sync;

struct DoorTableState<D, H> {
    hooks: H,
    attachment_generation: u64,
    latest_epoch: u64,
    closed: bool,
    handles: HashMap<Uuid, (DoorEpoch, Arc<D>)>,
}

impl<D, H> DoorTableState<D, H> {
    fn allocate_epoch(&mut self) -> Result<DoorEpoch, PoolError> {
        self.latest_epoch = self
            .latest_epoch
            .checked_add(1)
            .ok_or(PoolError::Unavailable)?;
        Ok(DoorEpoch(self.latest_epoch))
    }

    fn door_for_epoch(&self, id: Uuid, epoch: DoorEpoch) -> Option<Arc<D>> {
        let (stored_epoch, door) = self.handles.get(&id)?;
        (*stored_epoch == epoch).then(|| door.clone())
    }

    fn take_door_for_epoch(&mut self, id: Uuid, epoch: DoorEpoch) -> Option<Arc<D>> {
        let (stored_epoch, _) = self.handles.get(&id)?;
        if *stored_epoch != epoch {
            return None;
        }
        self.handles.remove(&id).map(|(_, door)| door)
    }
}

#[cfg(any(test, feature = "test-support"))]
type PublishPause = Arc<dyn Fn() -> RetirementFuture + Send + Sync>;

/// Couples visible doors to the pool's slot transitions and serializes replacement per account.
pub struct AccountSlotTable<D, H> {
    pool: Arc<AntigravityAccountPool>,
    doors: Mutex<DoorTableState<D, H>>,
    lifecycle: HashMap<Uuid, Arc<AsyncMutex<()>>>,
    apply_hooks: Box<ApplyHooks<D, H>>,
    retire_door: Arc<RetireDoor<D>>,
    replacement_tasks: TaskTracker,
    #[cfg(any(test, feature = "test-support"))]
    publish_pause: Mutex<Option<PublishPause>>,
    #[cfg(any(test, feature = "test-support"))]
    install_pause: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl<D: Send + Sync + 'static, H: Send + 'static> AccountSlotTable<D, H> {
    pub fn new<F: Future<Output = ()> + Send + 'static>(
        pool: Arc<AntigravityAccountPool>,
        hooks: H,
        apply: impl Fn(&H, &D) + Send + Sync + 'static,
        retire: impl Fn(Arc<D>) -> F + Send + Sync + 'static,
    ) -> Self {
        let lifecycle = pool
            .accounts()
            .map(|account| (account.account_id.uuid(), Arc::new(AsyncMutex::new(()))))
            .collect();
        Self {
            pool,
            doors: Mutex::new(DoorTableState {
                hooks,
                attachment_generation: 0,
                latest_epoch: 0,
                closed: false,
                handles: HashMap::new(),
            }),
            lifecycle,
            apply_hooks: Box::new(apply),
            retire_door: Arc::new(move |door| Box::pin(retire(door))),
            replacement_tasks: TaskTracker::new(),
            #[cfg(any(test, feature = "test-support"))]
            publish_pause: Mutex::default(),
            #[cfg(any(test, feature = "test-support"))]
            install_pause: Mutex::default(),
        }
    }

    pub fn install_boot(
        &self,
        id: Uuid,
        revision: i64,
        door: Arc<D>,
    ) -> Result<DoorEpoch, PoolError> {
        let mut doors = lock(&self.doors);
        if doors.closed {
            return Err(PoolError::Unavailable);
        }
        let epoch = doors.allocate_epoch()?;
        self.pool.record_boot_state(
            id,
            AccountSlotMachine::live_at_boot(revision, epoch, doors.attachment_generation),
        )?;
        (self.apply_hooks)(&doors.hooks, &door);
        doors.handles.insert(id, (epoch, door));
        Ok(epoch)
    }

    pub fn retire_at_boot(&self, id: Uuid, revision: i64) -> Result<(), PoolError> {
        let doors = lock(&self.doors);
        if doors.closed {
            return Err(PoolError::Unavailable);
        }
        self.pool.retire_at_boot(id, revision)
    }

    pub fn get(&self, id: Uuid) -> Option<Arc<D>> {
        self.passive_live_door(id).map(|(_, _, door)| door)
    }

    pub fn passive_live_door(&self, id: Uuid) -> Option<(i64, DoorEpoch, Arc<D>)> {
        let doors = lock(&self.doors);
        let (revision, epoch) = self.pool.passive_live_door(id).ok()?;
        Some((revision, epoch, doors.door_for_epoch(id, epoch)?))
    }

    pub fn live_doors(&self) -> Vec<Arc<D>> {
        let doors = lock(&self.doors);
        doors
            .handles
            .keys()
            .filter_map(|&id| {
                let (_, epoch) = self.pool.passive_live_door(id).ok()?;
                doors.door_for_epoch(id, epoch)
            })
            .collect()
    }

    pub fn with_hooks<T>(&self, read: impl FnOnce(&H) -> T) -> T {
        read(&lock(&self.doors).hooks)
    }

    pub fn install_attachment(&self, record: impl FnOnce(&mut H)) {
        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = lock(&self.install_pause).clone();
            if let Some(pause) = pause {
                pause();
            }
        }
        let mut doors = lock(&self.doors);
        if doors.closed {
            return;
        }
        let Some(attachment_generation) = doors.attachment_generation.checked_add(1) else {
            return;
        };
        record(&mut doors.hooks);
        doors.attachment_generation = attachment_generation;
        for (&id, (epoch, door)) in &doors.handles {
            let event = AccountSlotEvent::EndpointAttachmentUpdated {
                attachment_generation,
            };
            if let Ok(effects) = self.pool.transition_slot(id, event)
                && matches!(effects.as_slice(),
                    [AccountSlotEffect::AttachCurrentEndpointHooks { door_epoch, .. }] if door_epoch == epoch)
            {
                (self.apply_hooks)(&doors.hooks, door);
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_pause_after_start_before_publish(&self, pause: PublishPause) {
        *lock(&self.publish_pause) = Some(pause);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_pause_between_record_and_fanout(&self, pause: Arc<dyn Fn() + Send + Sync>) {
        *lock(&self.install_pause) = Some(pause);
    }

    pub async fn ensure_door_for_revision<
        F: Future<Output = Result<Arc<D>, PoolError>> + Send + 'static,
    >(
        self: &Arc<Self>,
        id: Uuid,
        lease: &DispatchLease,
        start: impl FnOnce(DoorEpoch) -> F + Send + 'static,
    ) -> Result<Arc<D>, PoolError> {
        if lease.account_id != id {
            return Err(PoolError::Unavailable);
        }
        let lifecycle = self
            .lifecycle
            .get(&id)
            .ok_or(PoolError::Unavailable)?
            .clone()
            .lock_owned()
            .await;
        let started = {
            let mut doors = lock(&self.doors);
            if doors.closed {
                return Err(PoolError::Unavailable);
            }
            let next_door_epoch = doors.allocate_epoch()?;
            let task_lease = lease.try_clone_lock()?;
            let effects = self
                .pool
                .transition_slot(
                    id,
                    AccountSlotEvent::DispatchRequested {
                        revision: lease.revision,
                        next_door_epoch,
                        endpoint_retired: false,
                    },
                )
                .map_err(|error| self.dispatch_error(id, error))?;
            let (old_door, next_door_epoch) = match effects.as_slice() {
                [AccountSlotEffect::UseExistingDoor { door_epoch }] => {
                    return doors
                        .door_for_epoch(id, *door_epoch)
                        .ok_or(PoolError::Unavailable);
                }
                [
                    AccountSlotEffect::RetireDoor { door_epoch },
                    AccountSlotEffect::StartReplacement {
                        next_door_epoch, ..
                    },
                ] => (doors.take_door_for_epoch(id, *door_epoch), *next_door_epoch),
                [
                    AccountSlotEffect::StartReplacement {
                        next_door_epoch, ..
                    },
                ] => (None, *next_door_epoch),
                _ => return Err(PoolError::Unavailable),
            };
            let replacement = ReplacementDropGuard {
                table: self.clone(),
                id,
                epoch: next_door_epoch,
                old_door,
                candidate: None,
                pending: true,
                _lease: task_lease,
                _lifecycle: lifecycle,
            };
            // The task owns both the lifecycle lock and the auth lease even if its caller drops.
            self.replacement_tasks.spawn(replacement.run(start))
        };
        started.await.map_err(|_| PoolError::Unavailable)?
    }

    fn dispatch_error(&self, id: Uuid, error: TransitionError<AccountSlotRefusal>) -> PoolError {
        match error {
            TransitionError::Domain(AccountSlotRefusal::EndpointRetired) => {
                PoolError::EndpointRetired
            }
            TransitionError::Domain(AccountSlotRefusal::RuntimeRetired) => {
                self.runtime_retired_error(id)
            }
            _ => PoolError::Unavailable,
        }
    }

    fn runtime_retired_error(&self, id: Uuid) -> PoolError {
        self.pool
            .account(id)
            .map_or(PoolError::Unavailable, |account| {
                PoolError::RuntimeRetired(account.label.as_str().to_owned())
            })
    }

    fn publish_started_door(
        &self,
        id: Uuid,
        epoch: DoorEpoch,
        candidate: &Arc<D>,
    ) -> Result<(), PoolError> {
        let mut doors = lock(&self.doors);
        if doors.closed {
            return Err(PoolError::Unavailable);
        }
        let effects = self
            .pool
            .transition_slot(
                id,
                AccountSlotEvent::ReplacementSucceeded {
                    door_epoch: epoch,
                    attachment_generation: doors.attachment_generation,
                },
            )
            .map_err(|_| PoolError::Unavailable)?;
        if matches!(effects.as_slice(),
            [AccountSlotEffect::AttachCurrentEndpointHooks { door_epoch, .. }] if *door_epoch == epoch)
        {
            (self.apply_hooks)(&doors.hooks, candidate);
            doors.handles.insert(id, (epoch, candidate.clone()));
            Ok(())
        } else if self.pool.is_endpoint_retired() {
            Err(PoolError::EndpointRetired)
        } else {
            Err(self.runtime_retired_error(id))
        }
    }

    pub fn on_exit(&self, id: Uuid, epoch: DoorEpoch) {
        let mut doors = lock(&self.doors);
        if doors.closed {
            return;
        }
        let Ok(effects) = self
            .pool
            .transition_slot(id, AccountSlotEvent::ProcessExited { door_epoch: epoch })
        else {
            return;
        };
        if effects.contains(&AccountSlotEffect::RetireDoor { door_epoch: epoch })
            && let Some(door) = doors.take_door_for_epoch(id, epoch)
        {
            self.spawn_retirement(door);
        }
    }

    fn spawn_retirement(&self, door: Arc<D>) {
        let retire = self.retire_door.clone();
        self.replacement_tasks
            .spawn(async move { retire(door).await });
    }

    pub async fn shutdown(&self) {
        {
            let mut doors = lock(&self.doors);
            doors.closed = true;
            for (id, (door_epoch, door)) in doors.handles.drain() {
                let _ = self
                    .pool
                    .transition_slot(id, AccountSlotEvent::ProcessExited { door_epoch });
                self.spawn_retirement(door);
            }
            self.replacement_tasks.close();
        }
        self.replacement_tasks.wait().await;
    }
}

struct ReplacementDropGuard<D: Send + Sync + 'static, H: Send + 'static> {
    table: Arc<AccountSlotTable<D, H>>,
    id: Uuid,
    epoch: DoorEpoch,
    old_door: Option<Arc<D>>,
    candidate: Option<Arc<D>>,
    pending: bool,
    _lease: DispatchLease,
    _lifecycle: OwnedMutexGuard<()>,
}

impl<D: Send + Sync + 'static, H: Send + 'static> ReplacementDropGuard<D, H> {
    async fn run<F: Future<Output = Result<Arc<D>, PoolError>>>(
        mut self,
        start: impl FnOnce(DoorEpoch) -> F,
    ) -> Result<Arc<D>, PoolError> {
        if let Some(old_door) = self.old_door.clone() {
            (self.table.retire_door)(old_door).await;
            self.old_door = None;
        }
        if lock(&self.table.doors).closed {
            return Err(PoolError::Unavailable);
        }
        let started = start(self.epoch).await?;
        self.candidate = Some(started.clone());
        #[cfg(any(test, feature = "test-support"))]
        {
            let pause = lock(&self.table.publish_pause).clone();
            if let Some(pause) = pause {
                pause().await;
            }
        }
        let published = self
            .table
            .publish_started_door(self.id, self.epoch, &started);
        if published.is_err() {
            (self.table.retire_door)(started.clone()).await;
        } else {
            self.pending = false;
        }
        self.candidate = None;
        published.map(|()| started)
    }
}

impl<D: Send + Sync + 'static, H: Send + 'static> Drop for ReplacementDropGuard<D, H> {
    fn drop(&mut self) {
        if !self.pending {
            return;
        }
        let _doors = lock(&self.table.doors);
        let door_epoch = self.epoch;
        if self
            .table
            .pool
            .transition_slot(self.id, AccountSlotEvent::ReplacementFailed { door_epoch })
            .is_err()
            && self.candidate.is_some()
        {
            // A hook panic can occur after the pure publication transition.
            let _ = self
                .table
                .pool
                .transition_slot(self.id, AccountSlotEvent::ProcessExited { door_epoch });
        }
        for door in self
            .old_door
            .take()
            .into_iter()
            .chain(self.candidate.take())
        {
            self.table.spawn_retirement(door);
        }
    }
}
