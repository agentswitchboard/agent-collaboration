//! A Claude endpoint whose sessions run under the owner's managed accounts: one
//! worker per profile, and every session on its own pinned profile's worker.
//! Selection, pins and dispatch admission stay with the account runtime behind
//! `ClaudeManagedAccounts`; this endpoint only starts workers and routes to them.
use super::{
    ConnectionShutdown, ExternalProviderBinding, ProviderOperationCompletion, RuntimeBinding,
    SupervisorInner,
    account_doors::{EndpointAttachments, EndpointEntry, apply_attachments_to_door, compose_door},
};
use collaboration_protocol::{ProviderBindingIdentity, SessionRef};
use futures_util::future::BoxFuture;
use std::{
    any::Any,
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex as StdMutex, PoisonError},
};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch};
use switchboard_account_controller::ReservationGuard;
use tokio_util::task::TaskTracker;

/// A profile chosen for a session the harness has not named yet. The reservation
/// holds the choice until the created session is pinned.
pub(crate) struct ClaudeCreateHold {
    pub(crate) profile: AccountProfileId,
    pub(crate) guard: ReservationGuard,
}

/// A worker started under one profile, initialized and confirmed on `epoch`.
/// Dropping `retire_on_drop` ends that epoch.
pub(crate) struct StartedClaudeWorker {
    pub(crate) binding: ExternalProviderBinding,
    pub(crate) epoch: DoorEpoch,
    pub(crate) retire_on_drop: Box<dyn Any + Send + Sync>,
}

/// The account runtime as a managed Claude endpoint uses it.
pub(crate) trait ClaudeManagedAccounts: Send + Sync {
    /// The profile a new session runs under, for the requested model.
    fn select_for_create<'a>(
        &'a self,
        model: Option<&'a str>,
    ) -> BoxFuture<'a, Result<ClaudeCreateHold, String>>;
    /// A worker for `profile`, started under its isolated configuration.
    fn start_worker(
        &self,
        profile: AccountProfileId,
        identity: ProviderBindingIdentity,
    ) -> BoxFuture<'_, Result<StartedClaudeWorker, String>>;
    /// Durably pin a session just created on the worker for `hold.profile`.
    fn bind_created<'a>(
        &'a self,
        session: &'a SessionRef,
        epoch: DoorEpoch,
        hold: ClaudeCreateHold,
    ) -> BoxFuture<'a, Result<(), String>>;
    /// The profile a known session is durably pinned to.
    fn pinned_profile<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, Result<Option<AccountProfileId>, String>>;
    /// Admit work for a pinned session on its profile's worker epoch.
    fn admit_dispatch(
        &self,
        session: &SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), String>;
}

/// The endpoint's boot worker, already confirmed, and the accounts that start the rest.
#[derive(Clone)]
pub(crate) struct ClaudeManagedBoot {
    pub(crate) accounts: Arc<dyn ClaudeManagedAccounts>,
    pub(crate) profile: AccountProfileId,
    pub(crate) epoch: DoorEpoch,
}

struct ClaudeDoor {
    binding: Arc<RuntimeBinding>,
    epoch: DoorEpoch,
    /// The boot worker's epoch ends with the endpoint's own retirement instead.
    _retire_on_drop: Option<Box<dyn Any + Send + Sync>>,
}

pub(super) struct ClaudeManagedTopology {
    accounts: Arc<dyn ClaudeManagedAccounts>,
    /// The endpoint lives as long as its boot worker.
    boot: Arc<RuntimeBinding>,
    doors: StdMutex<BTreeMap<AccountProfileId, ClaudeDoor>>,
    pins: StdMutex<HashMap<SessionRef, AccountProfileId>>,
    hooks: StdMutex<EndpointAttachments>,
    /// One worker start at a time, so a profile never gets two.
    starting: tokio::sync::Mutex<()>,
    exit_watchers: TaskTracker,
}

impl ClaudeManagedTopology {
    pub(super) fn new(boot: &ClaudeManagedBoot, door: Arc<RuntimeBinding>) -> Self {
        Self {
            accounts: boot.accounts.clone(),
            doors: StdMutex::new(BTreeMap::from([(
                boot.profile,
                ClaudeDoor {
                    binding: door.clone(),
                    epoch: boot.epoch,
                    _retire_on_drop: None,
                },
            )])),
            boot: door,
            pins: StdMutex::default(),
            hooks: StdMutex::default(),
            starting: tokio::sync::Mutex::new(()),
            exit_watchers: TaskTracker::new(),
        }
    }

    pub(super) fn is_active(&self) -> bool {
        !self.boot.retirement.is_cancelled()
    }

    fn live_door(&self, profile: AccountProfileId) -> Option<(Arc<RuntimeBinding>, DoorEpoch)> {
        self.doors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&profile)
            .filter(|door| !door.binding.retirement.is_cancelled())
            .map(|door| (door.binding.clone(), door.epoch))
    }

    fn pinned(&self, target: &SessionRef) -> Option<AccountProfileId> {
        self.pins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(target)
            .copied()
    }

    fn record_pin(&self, target: SessionRef, profile: AccountProfileId) {
        self.pins
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(target, profile);
    }

    /// The live worker of the session's pinned profile; never another profile's.
    pub(super) fn for_session(&self, target: &SessionRef) -> Option<Arc<RuntimeBinding>> {
        self.live_door(self.pinned(target)?).map(|(door, _)| door)
    }

    pub(super) fn live_doors(&self) -> Vec<Arc<RuntimeBinding>> {
        self.doors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|door| door.binding.clone())
            .collect()
    }

    pub(super) fn install_attachment(&self, record: impl FnOnce(&mut EndpointAttachments)) {
        let mut hooks = self.hooks.lock().unwrap_or_else(PoisonError::into_inner);
        record(&mut hooks);
        for door in self.live_doors() {
            if !door.retirement.is_cancelled() {
                apply_attachments_to_door(&hooks, &door);
            }
        }
    }

    pub(super) fn with_hooks<T>(&self, read: impl FnOnce(&EndpointAttachments) -> T) -> T {
        read(&self.hooks.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Stop every worker; each one's epoch ends as its door is let go.
    pub(super) async fn shutdown(&self) -> ConnectionShutdown {
        let doors = std::mem::take(&mut *self.doors.lock().unwrap_or_else(PoisonError::into_inner));
        let mut joined = true;
        for door in doors.values() {
            door.binding.owners.shutdown().await;
            joined &= matches!(
                door.binding.connection.shutdown().await,
                ConnectionShutdown::Stopped
            );
        }
        drop(doors);
        self.exit_watchers.close();
        self.exit_watchers.wait().await;
        if joined {
            ConnectionShutdown::Stopped
        } else {
            ConnectionShutdown::OwnerFailedToJoin
        }
    }
}

/// A create running on the worker selected for it. After the harness names the
/// session, the session is recorded and durably pinned before the create returns.
pub(super) struct ClaudeCreate {
    topology: Arc<ClaudeManagedTopology>,
    hold: ClaudeCreateHold,
    epoch: DoorEpoch,
}

impl ClaudeCreate {
    pub(super) async fn pin(
        self,
        inner: &SupervisorInner,
        operation_id: collaboration_protocol::OperationId,
        managed: bool,
        completion: ProviderOperationCompletion,
    ) -> ProviderOperationCompletion {
        let record = match &completion {
            ProviderOperationCompletion::Success {
                session_record: Some(record),
                ..
            }
            | ProviderOperationCompletion::FailureWithSession {
                session_record: record,
                ..
            } => record.as_ref().clone(),
            ProviderOperationCompletion::Success {
                session_record: None,
                ..
            }
            | ProviderOperationCompletion::DispatchMarkNotWritten(_)
            | ProviderOperationCompletion::Failure(_)
            | ProviderOperationCompletion::PromptStartFailed { .. }
            | ProviderOperationCompletion::Owned { .. } => return completion,
        };
        let target = record.target.clone();
        let profile = self.hold.profile;
        // A Central-registered create already wrote its record; an unregistered one
        // is written now so the pin has a row, and settlement writes it again.
        if !managed && let Err(error) = inner.store.lock().await.record_session(&record).await {
            return unpinned(completion, operation_id, &target, &error.to_string());
        }
        match self
            .topology
            .accounts
            .bind_created(&target, self.epoch, self.hold)
            .await
        {
            Ok(()) => {
                self.topology.record_pin(target, profile);
                completion
            }
            Err(reason) => unpinned(completion, operation_id, &target, &reason),
        }
    }
}

/// A created session that could not be pinned stays recorded, and its create fails.
fn unpinned(
    completion: ProviderOperationCompletion,
    operation_id: collaboration_protocol::OperationId,
    target: &SessionRef,
    reason: &str,
) -> ProviderOperationCompletion {
    tracing::warn!(%reason, "a created Claude session could not be pinned to its account");
    let failure = || {
        super::failure(
            collaboration_protocol::ConversationOperationFailureKind::Unavailable,
            collaboration_protocol::ConversationOperationFailureStage::Settlement,
            collaboration_protocol::ProviderOperationEffect::Applied,
            &format!(
                "the session was created but could not be pinned to its Claude account: {reason}"
            ),
            operation_id.clone(),
            Some(target.clone()),
        )
    };
    match completion {
        ProviderOperationCompletion::Success {
            session_record: Some(session_record),
            ..
        }
        | ProviderOperationCompletion::FailureWithSession { session_record, .. } => {
            ProviderOperationCompletion::FailureWithSession {
                failure: failure(),
                session_record,
            }
        }
        other @ (ProviderOperationCompletion::Success { .. }
        | ProviderOperationCompletion::DispatchMarkNotWritten(_)
        | ProviderOperationCompletion::Failure(_)
        | ProviderOperationCompletion::PromptStartFailed { .. }
        | ProviderOperationCompletion::Owned { .. }) => other,
    }
}

impl SupervisorInner {
    /// The live worker for `profile`, started under its own configuration when
    /// none is running. Its attachments and binding permit match the endpoint's.
    async fn claude_profile_door(
        &self,
        entry: &EndpointEntry,
        topology: &Arc<ClaudeManagedTopology>,
        profile: AccountProfileId,
    ) -> Result<(Arc<RuntimeBinding>, DoorEpoch), String> {
        if let Some(found) = topology.live_door(profile) {
            return Ok(found);
        }
        let _one_start = topology.starting.lock().await;
        if let Some(found) = topology.live_door(profile) {
            return Ok(found);
        }
        let started = topology
            .accounts
            .start_worker(profile, entry.identity.clone())
            .await?;
        let door = compose_door(
            started.binding,
            &self.clock,
            &self.store,
            &self.owner_hub,
            &self.mcp_tokens,
            entry.owner_sequence(),
            entry.requested_modes.clone(),
        );
        door.owners
            .install_binding_permit(self.uncertainty.slot(&entry.identity.endpoint));
        topology.with_hooks(|hooks| apply_attachments_to_door(hooks, &door));
        topology
            .doors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                profile,
                ClaudeDoor {
                    binding: door.clone(),
                    epoch: started.epoch,
                    _retire_on_drop: Some(started.retire_on_drop),
                },
            );
        // A worker that exits leaves the map, and its epoch ends with it.
        let weak = Arc::downgrade(topology);
        let retirement = door.retirement.clone();
        let epoch = started.epoch;
        topology.exit_watchers.spawn(async move {
            retirement.cancelled().await;
            if let Some(topology) = weak.upgrade() {
                let mut doors = topology
                    .doors
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if doors.get(&profile).is_some_and(|door| door.epoch == epoch) {
                    doors.remove(&profile);
                }
            }
        });
        Ok((door, started.epoch))
    }

    /// The worker a new session is created on: the profile selection chose for the
    /// requested model, its live worker reused or one started for it.
    pub(super) async fn claude_door_for_create(
        &self,
        entry: &EndpointEntry,
        topology: &Arc<ClaudeManagedTopology>,
        model: Option<&str>,
    ) -> Result<(Arc<RuntimeBinding>, ClaudeCreate), String> {
        let hold = topology.accounts.select_for_create(model).await?;
        let (door, epoch) = self
            .claude_profile_door(entry, topology, hold.profile)
            .await?;
        Ok((
            door,
            ClaudeCreate {
                topology: topology.clone(),
                hold,
                epoch,
            },
        ))
    }

    /// Route a known session to its pinned profile's worker, starting that worker
    /// if it is not running, and admit the session there. Never another profile.
    pub(super) async fn fence_claude_session(
        &self,
        entry: &EndpointEntry,
        topology: &Arc<ClaudeManagedTopology>,
        target: &SessionRef,
    ) -> Result<(), String> {
        let profile = match topology.pinned(target) {
            Some(profile) => profile,
            None => topology
                .accounts
                .pinned_profile(target)
                .await?
                .ok_or("this Claude session has no account pin")?,
        };
        let (_, epoch) = self.claude_profile_door(entry, topology, profile).await?;
        topology.accounts.admit_dispatch(target, profile, epoch)?;
        topology.record_pin(target.clone(), profile);
        Ok(())
    }
}
