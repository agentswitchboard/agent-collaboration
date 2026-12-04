//! Adopt provider IDs and replace failed session-owner incarnations.

use crate::binding_dispatch_permit::BindingUncertainty;
use crate::session_store_lane::{
    MarkedInput, SessionStoreLane, SessionStoreLaneTask, SessionStoreOfferError, StoreLaneHandover,
};
use acp_client_runtime::session_owner_task::{
    OwnerApprovalLifecycleEvent, SessionOwnerHandle, SessionOwnerTask,
};
use collaboration_protocol::{OperationId, SessionRef};
#[cfg(test)]
use provider_session_machines::harness_lifecycle::SlotEvidence;
#[cfg(test)]
use provider_session_machines::session_owner::DispatchAuthorization;
use provider_session_machines::{
    SessionGeneration,
    session_lifecycle_machine::SessionLifecycle,
    session_owner::{
        ConnectionEpoch, OwnerAddress, OwnerEvidence, OwnerIncarnation, OwnerInputEvidence,
    },
};
use router_clock::RuntimeClock;
use session_event_model::InputId;
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
    sync::{Arc, Mutex, MutexGuard},
};
use switchboard_approval_custody::SessionOwnerApprovalBindings;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub type ApprovalRunKey = (OwnerIncarnation, SessionGeneration);

#[derive(Clone)]
pub struct RegisteredOwner {
    pub address: OwnerAddress,
    pub handle: SessionOwnerHandle,
}

pub struct OwnerTaskLaunch {
    pub owner: RegisteredOwner,
    pub task: SessionOwnerTask,
    pub shutdown: CancellationToken,
    target_slot: Arc<std::sync::OnceLock<SessionRef>>,
}

#[derive(Clone)]
pub struct RegisteredSession {
    pub owner: RegisteredOwner,
    pub lane: SessionStoreLane,
}

pub struct SessionRegistration {
    pub session: RegisteredSession,
    pub launch: Option<(OwnerTaskLaunch, SessionStoreLaneTask)>,
}

pub struct FailedOwnerSettlement<Evidence = OwnerEvidence> {
    pub replacement: OwnerTaskLaunch,
    pub handover: StoreLaneHandover,
    pub slot_evidence: Evidence,
    pub inputs: Vec<FailedOwnerInput>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum FailedOwnerInput {
    KnownUnsent(MarkedInput),
    PotentiallyApplied(MarkedInput),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SessionOwnerRegistryError {
    #[error("this session id is already in use")]
    AlreadyOwned,
    #[error("this owner was already replaced")]
    Replaced,
    #[error(transparent)]
    StoreLane(#[from] SessionStoreOfferError),
}

struct OwnerEntry {
    owner: RegisteredOwner,
    shutdown: CancellationToken,
    target_slot: Arc<std::sync::OnceLock<SessionRef>>,
}

struct SessionEntry {
    owner: OwnerEntry,
    lane: SessionStoreLane,
}

#[derive(Default)]
struct RegistryEntries {
    sessions: BTreeMap<SessionRef, SessionEntry>,
    creates: BTreeMap<OperationId, OwnerEntry>,
}

pub struct SessionOwnerRegistry {
    entries: Mutex<RegistryEntries>,
    binding: Arc<std::sync::OnceLock<Arc<BindingUncertainty>>>,
    approval_bindings:
        Arc<std::sync::OnceLock<SessionOwnerApprovalBindings<SessionRef, ApprovalRunKey>>>,
    store: Arc<AsyncMutex<ProviderOperationStore>>,
    clock: Arc<dyn RuntimeClock>,
    mailbox_capacity: NonZeroUsize,
    completion_capacity: NonZeroUsize,
}

impl SessionOwnerRegistry {
    pub fn new(
        store: Arc<AsyncMutex<ProviderOperationStore>>,
        clock: Arc<dyn RuntimeClock>,
        mailbox_capacity: NonZeroUsize,
        completion_capacity: NonZeroUsize,
    ) -> Self {
        Self {
            entries: Mutex::default(),
            binding: Arc::default(),
            approval_bindings: Arc::default(),
            store,
            clock,
            mailbox_capacity,
            completion_capacity,
        }
    }

    pub(crate) fn install_binding_permit(&self, binding: Arc<BindingUncertainty>) {
        let _already_installed = self.binding.set(binding);
    }

    pub(crate) fn install_approval_binding_hook(
        &self,
        hook: SessionOwnerApprovalBindings<SessionRef, ApprovalRunKey>,
    ) {
        if self.approval_bindings.set(hook).is_ok()
            && let Some(installed) = self.approval_bindings.get()
        {
            let existing: Vec<_> =
                self.entries()
                    .sessions
                    .iter()
                    .map(|(target, entry)| {
                        let run = match entry.owner.owner.handle.snapshots().borrow().lifecycle {
                            SessionLifecycle::Live { generation }
                            | SessionLifecycle::Loading { generation, .. } => {
                                Some((entry.owner.owner.address.incarnation, generation))
                            }
                            SessionLifecycle::Closing { .. }
                            | SessionLifecycle::NotLoaded { .. } => None,
                        };
                        (target.clone(), String::from(target.session_id.clone()), run)
                    })
                    .collect();
            installed.bind_existing_session_runs(existing);
        }
    }

    pub(crate) fn retire_approval_binding(&self, target: &SessionRef) {
        if let Some(hook) = self.approval_bindings.get() {
            let provider_session_id = String::from(target.session_id.clone());
            hook.retire_session(target, &provider_session_id);
        }
    }

    #[cfg(test)]
    pub(crate) fn close_approval_run_for_test(
        &self,
        target: &SessionRef,
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
    ) -> bool {
        let Some(hook) = self.approval_bindings.get() else {
            return false;
        };
        let provider_session_id = String::from(target.session_id.clone());
        hook.close_session_run(target, &provider_session_id, &(incarnation, generation))
    }

    fn entries(&self) -> MutexGuard<'_, RegistryEntries> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn session(&self, target: &SessionRef) -> Option<RegisteredSession> {
        self.entries()
            .sessions
            .get(target)
            .map(SessionEntry::registered)
    }

    pub fn get_or_insert(
        &self,
        target: SessionRef,
        connection_epoch: ConnectionEpoch,
    ) -> SessionRegistration {
        use std::collections::btree_map::Entry;
        let mut entries = self.entries();
        match entries.sessions.entry(target.clone()) {
            Entry::Occupied(entry) => SessionRegistration {
                session: entry.get().registered(),
                launch: None,
            },
            Entry::Vacant(entry) => {
                let launch = self.launch(connection_epoch);
                let _already_set = launch.target_slot.set(target.clone());
                let (lane, lane_task) =
                    self.new_lane(launch.owner.address.incarnation, target.clone());
                let saved = SessionEntry {
                    owner: OwnerEntry::from(&launch),
                    lane,
                };
                let session = saved.registered();
                entry.insert(saved);
                drop(entries);
                if let Some(hook) = self.approval_bindings.get() {
                    hook.bind_session(&target, String::from(target.session_id.clone()));
                }
                SessionRegistration {
                    session,
                    launch: Some((launch, lane_task)),
                }
            }
        }
    }

    pub fn begin_create(
        &self,
        operation: OperationId,
        connection_epoch: ConnectionEpoch,
    ) -> Result<OwnerTaskLaunch, SessionOwnerRegistryError> {
        use std::collections::btree_map::Entry;
        let mut entries = self.entries();
        match entries.creates.entry(operation) {
            Entry::Occupied(_) => Err(SessionOwnerRegistryError::AlreadyOwned),
            Entry::Vacant(entry) => {
                let launch = self.launch(connection_epoch);
                entry.insert(OwnerEntry::from(&launch));
                Ok(launch)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn provisional_owner(&self, operation: &OperationId) -> Option<RegisteredOwner> {
        self.entries()
            .creates
            .get(operation)
            .map(|entry| entry.owner.clone())
    }

    pub fn adopt(
        &self,
        operation: &OperationId,
        incarnation: OwnerIncarnation,
        target: SessionRef,
    ) -> Result<(RegisteredSession, SessionStoreLaneTask), SessionOwnerRegistryError> {
        let mut entries = self.entries();
        if entries
            .creates
            .get(operation)
            .is_none_or(|entry| entry.owner.address.incarnation != incarnation)
        {
            return Err(SessionOwnerRegistryError::Replaced);
        }
        if entries.sessions.contains_key(&target) {
            return Err(SessionOwnerRegistryError::AlreadyOwned);
        }
        let owner = entries
            .creates
            .remove(operation)
            .ok_or(SessionOwnerRegistryError::Replaced)?;
        let _already_set = owner.target_slot.set(target.clone());
        let (lane, lane_task) = self.new_lane(incarnation, target.clone());
        let saved = SessionEntry { owner, lane };
        let session = saved.registered();
        entries.sessions.insert(target.clone(), saved);
        drop(entries);
        if let Some(hook) = self.approval_bindings.get() {
            hook.bind_session(&target, String::from(target.session_id.clone()));
        }
        Ok((session, lane_task))
    }

    /// An abandoned provisional create remains potentially applied.
    pub fn retire_create(
        &self,
        operation: &OperationId,
        incarnation: OwnerIncarnation,
    ) -> Result<(), SessionOwnerRegistryError> {
        let mut entries = self.entries();
        if entries
            .creates
            .get(operation)
            .is_none_or(|entry| entry.owner.address.incarnation != incarnation)
        {
            return Err(SessionOwnerRegistryError::Replaced);
        }
        if let Some(entry) = entries.creates.remove(operation) {
            entry.shutdown.cancel();
        }
        Ok(())
    }

    pub(crate) fn replace_failed_with(
        &self,
        target: &SessionRef,
        failed: OwnerIncarnation,
        connection: ConnectionEpoch,
        mut asked_inputs: BTreeSet<InputId>,
        give_up_owner: impl FnOnce(OwnerIncarnation, &BTreeSet<InputId>) -> OwnerEvidence,
    ) -> Result<FailedOwnerSettlement<OwnerEvidence>, SessionOwnerRegistryError> {
        let mut entries = self.entries();
        let current = entries
            .sessions
            .get_mut(target)
            .filter(|entry| entry.owner.owner.address.incarnation == failed)
            .ok_or(SessionOwnerRegistryError::Replaced)?;
        let accepted_marks = current.lane.accepted_marks(failed);
        asked_inputs.extend(accepted_marks.iter().map(|marked| marked.input.clone()));
        let slot_evidence = give_up_owner(failed, &asked_inputs);
        let mut cleanups = Vec::new();
        let mut inputs = Vec::new();
        for marked in accepted_marks {
            if owner_proved_unsent(slot_evidence.get(&marked.input)) {
                cleanups.push(marked.clone());
                inputs.push(FailedOwnerInput::KnownUnsent(marked));
            } else {
                inputs.push(FailedOwnerInput::PotentiallyApplied(marked));
            }
        }
        let replacement = self.launch(connection);
        let _already_set = replacement.target_slot.set(target.clone());
        let handover =
            current
                .lane
                .handover(failed, replacement.owner.address.incarnation, cleanups)?;
        current.owner.shutdown.cancel();
        current.owner = OwnerEntry::from(&replacement);
        drop(entries);
        if let Some(hook) = self.approval_bindings.get() {
            hook.bind_session(target, String::from(target.session_id.clone()));
        }
        Ok(FailedOwnerSettlement {
            replacement,
            handover,
            slot_evidence,
            inputs,
        })
    }

    fn launch(&self, connection_epoch: ConnectionEpoch) -> OwnerTaskLaunch {
        let address = OwnerAddress {
            incarnation: OwnerIncarnation(Uuid::now_v7()),
            connection_epoch,
        };
        let target_slot = Arc::new(std::sync::OnceLock::<SessionRef>::new());
        let observer_target = Arc::clone(&target_slot);
        let observer_bindings = Arc::clone(&self.approval_bindings);
        let (task, handle) = SessionOwnerTask::new(
            address,
            Arc::clone(&self.clock),
            self.mailbox_capacity,
            self.completion_capacity,
        );
        let task = task.with_lifecycle_observer(move |event| {
            let (Some(target), Some(hook)) = (observer_target.get(), observer_bindings.get())
            else {
                return;
            };
            let provider_session_id = String::from(target.session_id.clone());
            match event {
                OwnerApprovalLifecycleEvent::RunActivated {
                    incarnation,
                    generation,
                } => hook.bind_session_run(target, provider_session_id, (incarnation, generation)),
                OwnerApprovalLifecycleEvent::RunClosed {
                    incarnation,
                    generation,
                } => {
                    let _retired = hook.close_session_run(
                        target,
                        &provider_session_id,
                        &(incarnation, generation),
                    );
                }
            }
        });
        OwnerTaskLaunch {
            owner: RegisteredOwner { address, handle },
            task,
            shutdown: CancellationToken::new(),
            target_slot,
        }
    }

    fn new_lane(
        &self,
        incarnation: OwnerIncarnation,
        target: SessionRef,
    ) -> (SessionStoreLane, SessionStoreLaneTask) {
        SessionStoreLane::with_binding(
            incarnation,
            target,
            Arc::clone(&self.store),
            Arc::clone(&self.clock),
            Arc::clone(&self.binding),
        )
    }
}

pub(super) fn owner_proved_unsent(evidence: Option<&OwnerInputEvidence>) -> bool {
    matches!(
        evidence,
        Some(OwnerInputEvidence::Withdrawn { .. } | OwnerInputEvidence::NeverOffered)
    )
}

/// Project the complete ACP snapshot used by the raw-slot registry fixture.
#[cfg(test)]
fn answer_complete_acp_snapshot(
    inputs: &BTreeSet<InputId>,
    slots: &[(DispatchAuthorization, SlotEvidence)],
) -> OwnerEvidence {
    let mut by_input = BTreeMap::<InputId, Vec<_>>::new();
    for (authorization, evidence) in slots {
        by_input
            .entry(authorization.input_id.clone())
            .or_default()
            .push((authorization.clone(), *evidence));
    }
    inputs
        .iter()
        .map(|input| {
            let answer = match by_input.remove(input) {
                None => OwnerInputEvidence::NeverOffered,
                Some(slots) if slots.iter().any(|(_, slot)| *slot == SlotEvidence::Taken) => {
                    OwnerInputEvidence::Taken { slots }
                }
                Some(slots) if slots.iter().all(|(_, slot)| *slot == SlotEvidence::Revoked) => {
                    OwnerInputEvidence::Withdrawn { slots }
                }
                Some(slots) => OwnerInputEvidence::NoEvidence { slots },
            };
            (input.clone(), answer)
        })
        .collect()
}

impl From<&OwnerTaskLaunch> for OwnerEntry {
    fn from(launch: &OwnerTaskLaunch) -> Self {
        Self {
            owner: launch.owner.clone(),
            shutdown: launch.shutdown.clone(),
            target_slot: Arc::clone(&launch.target_slot),
        }
    }
}

impl SessionEntry {
    fn registered(&self) -> RegisteredSession {
        RegisteredSession {
            owner: self.owner.owner.clone(),
            lane: self.lane.clone(),
        }
    }
}

#[cfg(test)]
#[path = "session_owner_registry_test.rs"]
mod tests;
