//! Host-owned admission and settlement for external ACP provider operations.

mod harness_connection;
mod provider_admission_policy;
pub use harness_connection::{
    ConnectionShutdown, ExternalProviderBinding, HarnessConnection, PromptRefusal,
    PromptSelectionRefusal,
};
#[cfg(any(test, feature = "test-support"))]
pub(crate) use harness_connection::{FixtureOwnerDoorSlot, HarnessConnectionTestSupport};
#[cfg(test)]
pub(crate) mod coded_restore_failure_cases;
mod operation_failure_cause;
pub(crate) use operation_failure_cause::OperationFailureCause;
mod provider_operation_admission;
mod provider_operation_index;
#[cfg(any(test, feature = "test-support"))]
pub use provider_operation_index::HeldResult;
use provider_operation_index::{LiveOperation, LiveOperations, UncertaintyCells};
mod provider_notice_delivery;
mod provider_operation_failure;
mod provider_operation_finish;
mod provider_operation_handoff;
#[cfg(test)]
#[path = "external_provider_supervisor/provider_operation_property_test.rs"]
mod provider_operation_properties;
mod provider_owner_delivery;
#[cfg(test)]
pub(crate) mod retention_fixture;
#[cfg(test)]
mod retention_signals_test;
pub use provider_notice_delivery::ManagedAcpNoticeAdapter;
pub(crate) use provider_owner_delivery::ExactTurnSteer;
mod provider_owner_operations;
mod provider_owner_prompt;
pub(crate) use provider_owner_prompt::{SessionQueuePlan, WarmRun};
mod provider_prompt_contents;
pub use provider_prompt_contents::{PromptBusyPolicy, ProviderPromptContentsRequest};
mod provider_conversation_backend;
mod provider_conversation_start;
mod provider_create_result;
#[cfg(any(test, feature = "test-support"))]
pub(crate) use provider_create_result::provider_create_failure;
mod provider_full_access_guard;
mod provider_session_inspection;
mod provider_session_lifecycle;
mod provider_session_scratch;
pub(crate) use provider_session_scratch::PrepareProviderScratch;
mod provider_settings_control;
pub(crate) mod restore_failure_text;
#[cfg(test)]
pub(crate) use provider_settings_control::snapshot_settings;
#[cfg(any(test, feature = "test-support"))]
mod supervisor_named_points;
#[cfg(test)]
mod supervisor_test_pauses;
#[cfg(test)]
pub(crate) use provider_operation_failure::assert_failure;
#[cfg(not(test))]
use provider_operation_failure::runtime_failure;
#[cfg(test)]
pub(crate) use provider_operation_failure::runtime_failure;
use provider_operation_failure::{admission_failure, invalid_setting_failure};

use crate::provider_operation_custody::CustodyEnd;
use crate::provider_operation_settlement::{
    ProviderOperationCompletion, effective_settings, optional_message_text,
    provider_applied_setting, provider_failed_setting, provider_session_record,
};
use crate::provider_queue_operation_registry::ProviderQueueOperationRegistry;
use crate::provider_session_setup::BindingSessionSetup;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_contracts::ProviderConversationFuture;
use collaboration_contracts::ProviderSessionInspectFuture;
use collaboration_contracts::ProviderSettingsFuture;
use collaboration_contracts::SessionTokenAtCreation;
use collaboration_protocol::{
    ConversationAdmissionState, ConversationBindingIdentity, ConversationCancelRequest,
    ConversationCloseRequest, ConversationCreateRequest, ConversationLoadRequest,
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationReconcileRequest,
    ConversationOperationSettlement, ConversationOperationShowRequest,
    ConversationOperationSnapshot, ConversationOperationSubmission,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest,
    ConversationOperationWaitResult, ConversationOutputUnavailableReason,
    ConversationPromptRequest, ConversationResumeRequest, EndpointRef, NonEmptyText, OperationId,
    ProviderBindingIdentity, ProviderIdentity, ProviderOperationEffect, ProviderOperationKind,
    ProviderOperationStage, ProviderReconciliationState, ProviderSessionInspectRequest,
    ProviderSettingsAcceptRequest, ProviderSettingsSetRequest, SessionId, SessionRef,
};
#[cfg(test)]
pub(crate) use provider_settings_control::{failure as settings_failure, setting_outcome_unknown};
use session_event_model::CapabilityReport;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};
use switchboard_session_store::ProviderOperationAdmission;
use switchboard_session_store::ProviderOperationAdmissionResult;
use switchboard_session_store::ProviderOperationRecord;
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store::conversation_operation_snapshot as snapshot_from_record;
use tokio::sync::Mutex;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

const MAX_RETAINED_SETTLEMENTS: usize = 256;
const OPERATION_DRAIN_BUDGET: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct ExternalProviderSupervisor {
    inner: Arc<SupervisorInner>,
}

struct SupervisorInner {
    bindings: HashMap<EndpointRef, Arc<RuntimeBinding>>,
    store: Arc<Mutex<ProviderOperationStore>>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    central_start_admission:
        std::sync::OnceLock<crate::provider_session_registration::ProviderSessionRegistration>,
    central_registration_stop: CancellationToken,
    session_token_at_creation: Arc<dyn SessionTokenAtCreation>,
    live_operations: Arc<StdMutex<LiveOperations>>,
    operation_tasks: TaskTracker,
    operation_cleanup_cancel: tokio_util::sync::CancellationToken,
    /// Each binding's unknown outcomes: the one place admission asks
    /// whether an earlier send's outcome is unknown (design note §14.1).
    uncertainty: UncertaintyCells,
    /// Wakes schedulers on publication and retention when custody ends.
    completions: tokio::sync::watch::Sender<u64>,
    queued_operations: ProviderQueueOperationRegistry,
    prepare_scratch: Option<PrepareProviderScratch>,
    settings_catalogs:
        Arc<Mutex<HashMap<SessionRef, provider_session_machines::ProviderSettingsCatalog>>>,
    started_at_ms: i64,
    #[cfg(test)]
    owner_hub: Arc<switchboard_session_events::ProviderSessionEventHub>,
    #[cfg(test)]
    admission_test_pause: StdMutex<Option<AdmissionTestPause>>,
    #[cfg(test)]
    admission_before_reservation_test_pause: StdMutex<Option<AdmissionTestPause>>,
    #[cfg(test)]
    before_owner_prompt_test_pause: StdMutex<Option<(OperationId, AdmissionTestPause)>>,
    #[cfg(test)]
    reconcile_test_pause: StdMutex<
        Option<(
            supervisor_test_pauses::ReconcilePausePoint,
            AdmissionTestPause,
        )>,
    >,
    #[cfg(test)]
    dispatch_mark_test_pause: StdMutex<Option<AdmissionTestPause>>,
    #[cfg(test)]
    cancel_admission_test_pause: StdMutex<Option<AdmissionTestPause>>,
    /// Pauses the next steer after its injection reply, before it reads the
    /// joined turn's approver.
    #[cfg(test)]
    steer_reply_test_pause: StdMutex<Option<AdmissionTestPause>>,
    /// Pauses the next steer with its approver records pinned, before its
    /// injection is sent.
    #[cfg(test)]
    steer_injection_test_pause: StdMutex<Option<AdmissionTestPause>>,
    /// Pauses one operation after its result is visible and waiters are notified.
    #[cfg(test)]
    result_published_test_pause: StdMutex<Option<(OperationId, AdmissionTestPause)>>,
}

#[cfg(test)]
struct AdmissionTestPause {
    entered: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

struct RuntimeBinding {
    identity: ProviderBindingIdentity,
    connection: Arc<dyn HarnessConnection>,
    retirement: CancellationToken,
    session_setup: BindingSessionSetup,
    #[cfg(any(test, feature = "test-support"))]
    owner_door_slot: FixtureOwnerDoorSlot,
    owners: Arc<crate::session_owner_door::SessionOwnerDoor>,
}

impl ExternalProviderSupervisor {
    /// Host composition calls this before serving its provider entry points.
    pub(crate) fn require_central_start_authority(
        &self,
        calls: switchboard_message_system::CentralWorkPort,
        custody: codex_router_secret_store::data_key_custody::KeychainDataKeyCustody,
    ) {
        self.inner.central_start_admission.get_or_init(|| {
            crate::provider_session_registration::ProviderSessionRegistration::new(
                calls,
                custody,
                self.inner.store.clone(),
                self.inner.clock.clone(),
            )
        });
    }

    pub(crate) async fn start_central_registration_reconciliation(
        &self,
        status: tokio::sync::watch::Receiver<switchboard_message_system::MessageSystemObservation>,
    ) {
        let Some(registrar) = self.inner.central_start_admission.get().cloned() else {
            return;
        };
        let Ok(startup_rows) = registrar.install_read_scope_and_snapshot().await else {
            tracing::warn!("Central session registration startup scan was unavailable");
            return;
        };
        let inner = Arc::downgrade(&self.inner);
        let stopped = self.inner.central_registration_stop.clone();
        self.inner.operation_tasks.spawn(async move {
            tokio::select! {
                () = stopped.cancelled() => {},
                () = registrar.watch_registrations(startup_rows, status, stopped.clone(), move |target| {
                    let inner = inner.clone();
                    async move {
                        if let Some(inner) = inner.upgrade()
                            && let Some(binding) = inner.bindings.get(&target.endpoint)
                        {
                            binding.owners.retire_centrally_settled(&target).await;
                        }
                    }
                }) => {},
            }
        });
    }

    pub(crate) fn queued_operation_registry(&self) -> &ProviderQueueOperationRegistry {
        &self.inner.queued_operations
    }

    /// Sets the work-roots rule sessions on `endpoint` start with (D1 R18);
    /// the binding keeps it, so every path that restores one of its
    /// sessions rebuilds the same roots.
    pub(crate) fn set_work_roots(
        &self,
        endpoint: &EndpointRef,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    ) {
        if let Some(binding) = self.inner.bindings.get(endpoint) {
            binding.session_setup.set_work_roots(work_roots);
        }
    }

    fn work_roots_for(
        &self,
        endpoint: &EndpointRef,
    ) -> crate::provider_session_setup::session_work_roots::ProviderWorkRoots {
        self.inner
            .bindings
            .get(endpoint)
            .map(|binding| binding.session_setup.work_roots())
            .unwrap_or_default()
    }

    /// The provider a binding runs, for checks made before anything reaches it.
    fn provider_kind_for(
        &self,
        endpoint: &EndpointRef,
    ) -> Option<collaboration_protocol::ProviderKind> {
        self.inner
            .bindings
            .get(endpoint)
            .map(|entry| entry.identity.runtime.provider)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn fixture_owner_door_slot(
        &self,
        endpoint: &EndpointRef,
    ) -> Option<&FixtureOwnerDoorSlot> {
        self.inner
            .bindings
            .get(endpoint)
            .map(|entry| &entry.owner_door_slot)
    }

    pub(crate) fn session_owner_for(
        &self,
        target: &SessionRef,
    ) -> Result<
        Arc<crate::session_owner_door::SessionOwnerAddress>,
        crate::session_owner_door::OwnerDoorError,
    > {
        let binding = self
            .inner
            .bindings
            .get(&target.endpoint)
            .ok_or(crate::session_owner_door::OwnerDoorError::Unavailable)?;
        binding
            .owners
            .open(target.clone(), binding.session_setup.work_roots())
    }

    fn owner_door(
        &self,
        endpoint: &EndpointRef,
    ) -> Option<Arc<crate::session_owner_door::SessionOwnerDoor>> {
        self.inner
            .bindings
            .get(endpoint)
            .map(|binding| binding.owners.clone())
    }

    pub(crate) fn owner_session_snapshot(
        &self,
        target: &SessionRef,
    ) -> Option<provider_session_machines::session_owner::SessionSnapshot> {
        let owner = self
            .inner
            .bindings
            .get(&target.endpoint)?
            .owners
            .existing(target)?;
        let snapshot = owner.snapshots().borrow().clone();
        Some(snapshot)
    }

    pub(crate) fn has_binding(&self, endpoint: &EndpointRef) -> bool {
        self.inner.bindings.contains_key(endpoint)
    }

    pub(crate) fn clock(&self) -> Arc<dyn router_clock::RuntimeClock> {
        self.inner.clock.clone()
    }

    pub(crate) async fn session_capabilities(
        &self,
        target: &SessionRef,
    ) -> Option<CapabilityReport> {
        let binding = self.inner.bindings.get(&target.endpoint)?;
        let observed = self.observed_capabilities(target);
        Some(binding.connection.capabilities(observed).await)
    }

    fn observed_capabilities(&self, target: &SessionRef) -> Option<CapabilityReport> {
        self.owner_session_snapshot(target)?.projection.capabilities
    }

    pub(crate) async fn owner_session_catalog(
        &self,
        target: &SessionRef,
    ) -> Option<provider_session_machines::ProviderSettingsCatalog> {
        let owner = self
            .inner
            .bindings
            .get(&target.endpoint)?
            .owners
            .existing(target)?;
        owner.catalog().await
    }

    pub(crate) fn owner_session_activity(
        &self,
        target: &SessionRef,
    ) -> provider_session_machines::ProviderSessionActivity {
        use provider_session_machines::ProviderSessionActivity;
        use provider_session_machines::{
            session_lifecycle_machine::SessionLifecycle, session_turn_machine::SessionTurn,
        };
        match self.owner_session_snapshot(target) {
            Some(snapshot) if matches!(snapshot.lifecycle, SessionLifecycle::Live { .. }) => {
                match snapshot.turn {
                    SessionTurn::Idle => ProviderSessionActivity::Idle,
                    _ => ProviderSessionActivity::Running,
                }
            }
            _ => ProviderSessionActivity::NotLoaded,
        }
    }

    pub(crate) async fn cancel_waiting_owner_inputs(&self) {
        for binding in self.inner.bindings.values() {
            binding.owners.cancel_waiting_inputs().await;
        }
    }

    /// Records `operation_id` as an unknown outcome on its binding's
    /// uncertainty cell, as its live owner or the start-up seed would.
    #[cfg(test)]
    pub(crate) async fn record_unknown_for_test(
        &self,
        operation_id: &OperationId,
        binding: &ProviderBindingIdentity,
        target: Option<SessionRef>,
    ) {
        if let Ok(cell) = self.inner.binding_uncertainty(binding).await
            && let Some(record) = cell.outcomes.get()
        {
            crate::binding_dispatch_permit::lock(record).record_unknown(
                operation_id.clone(),
                target,
                crate::binding_dispatch_permit::UnknownRecovery::Blocks,
            );
        }
    }

    /// A receiver that wakes after each live operation publishes its result. Subscribe
    /// before checking an operation, so a completion in between is not missed.
    #[must_use]
    pub fn subscribe_completions(&self) -> tokio::sync::watch::Receiver<u64> {
        self.inner.completions.subscribe()
    }

    #[must_use]
    pub fn live_operation_ids(&self) -> std::collections::HashSet<OperationId> {
        self.inner
            .live_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .custodians()
            .map(|(operation_id, _)| operation_id.clone())
            .collect()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn new(
        bindings: Vec<ExternalProviderBinding>,
        store: Arc<Mutex<ProviderOperationStore>>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, &'static str> {
        Self::new_with_hub(bindings, store, None, None, clock)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn new_with_hub(
        bindings: Vec<ExternalProviderBinding>,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
        prepare_scratch: Option<PrepareProviderScratch>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, &'static str> {
        Self::new_with_session_tokens(
            bindings,
            store,
            hub,
            prepare_scratch,
            clock,
            Arc::new(collaboration_contracts::V0SessionTokenIssuer),
        )
    }

    pub(crate) fn new_with_session_tokens(
        bindings: Vec<ExternalProviderBinding>,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
        prepare_scratch: Option<PrepareProviderScratch>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        session_token_at_creation: Arc<dyn SessionTokenAtCreation>,
    ) -> Result<Self, &'static str> {
        let started_at_ms = clock.utc_now().timestamp_millis();
        let queued_operations = ProviderQueueOperationRegistry::new(clock.clone());
        let owner_hub = hub.unwrap_or_else(|| {
            Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
                Arc::clone(&store),
                clock.clone(),
            ))
        });
        let mut runtimes = HashMap::with_capacity(bindings.len());
        let live_operations = Arc::new(StdMutex::new(LiveOperations::default()));
        let completions = tokio::sync::watch::channel(0_u64).0;
        let on_custody_end: Arc<dyn Fn() + Send + Sync> = {
            let operations = Arc::downgrade(&live_operations);
            let completions = completions.clone();
            Arc::new(move || {
                if let Some(operations) = operations.upgrade() {
                    operations
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .trim_results();
                    completions.send_modify(|revision| *revision = revision.wrapping_add(1));
                }
            })
        };
        let uncertainty = UncertaintyCells::default();
        let settings_catalogs = Arc::new(Mutex::new(HashMap::new()));
        for binding in bindings {
            let endpoint = binding.identity.endpoint.clone();
            if runtimes.contains_key(&endpoint) {
                return Err("external provider endpoint binding must be unique");
            }
            #[cfg(any(test, feature = "test-support"))]
            let owner_door_slot = binding.test_support.owner_door_slot.clone();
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
                );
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
            let permit = uncertainty.slot(&endpoint);
            permit.identity.get_or_init(|| binding.identity.clone());
            let operations = Arc::downgrade(&live_operations);
            let dispatch_operations = operations.clone();
            let repair_operations = operations.clone();
            let wake_retention = Arc::clone(&on_custody_end);
            let permit_for_release = Arc::downgrade(&permit);
            let on_custody_end: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                wake_retention();
                if let Some(permit) = permit_for_release.upgrade() {
                    permit.eligibility_changed();
                }
            });
            let generation = binding.identity.generation.clone();
            let repair_generation = generation.clone();
            permit.lane_custody.get_or_init(|| {
                Arc::new(move |target, operation| {
                    operations
                        .upgrade()?
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .begin_lane_write(
                            operation,
                            &generation,
                            target,
                            Arc::clone(&on_custody_end),
                        )
                })
            });
            permit.late_prompt_repair.get_or_init(|| {
                Arc::new(move |target, operation, identity| {
                    repair_operations
                        .upgrade()?
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .operations
                        .get(operation)?
                        .authorize_late_prompt_repair(&repair_generation, target, identity)
                })
            });
            let dispatch_binding = binding.identity.clone();
            permit.live_dispatch_blocker.get_or_init(|| {
                use provider_admission_policy::{AdmissionClass, AdmissionMode, AdmissionRequest};
                Arc::new(move |operation, target, ended_turn| {
                    let index = dispatch_operations.upgrade()?;
                    let index = index
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let request = AdmissionRequest {
                        operation,
                        kind: ProviderOperationKind::ConversationPrompt,
                        target: Some(target),
                        mode: AdmissionMode::deferred(AdmissionClass::Independent),
                    };
                    index.lane_mark_conflict(&dispatch_binding, request, ended_turn)
                })
            });
            owners.install_binding_permit(permit);
            runtimes.insert(
                endpoint,
                Arc::new(RuntimeBinding {
                    identity: binding.identity,
                    connection: binding.connection,
                    retirement: binding.retirement,
                    session_setup: BindingSessionSetup::default(),
                    #[cfg(any(test, feature = "test-support"))]
                    owner_door_slot,
                    owners,
                }),
            );
        }
        Ok(Self {
            inner: Arc::new(SupervisorInner {
                bindings: runtimes,
                store,
                clock,
                central_start_admission: std::sync::OnceLock::new(),
                central_registration_stop: CancellationToken::new(),
                session_token_at_creation,
                live_operations,
                operation_tasks: TaskTracker::new(),
                operation_cleanup_cancel: tokio_util::sync::CancellationToken::new(),
                uncertainty,
                completions,
                queued_operations,
                prepare_scratch,
                settings_catalogs,
                started_at_ms,
                #[cfg(test)]
                owner_hub,
                #[cfg(test)]
                admission_test_pause: StdMutex::new(None),
                #[cfg(test)]
                admission_before_reservation_test_pause: StdMutex::new(None),
                #[cfg(test)]
                before_owner_prompt_test_pause: StdMutex::new(None),
                #[cfg(test)]
                reconcile_test_pause: StdMutex::new(None),
                #[cfg(test)]
                dispatch_mark_test_pause: StdMutex::new(None),
                #[cfg(test)]
                cancel_admission_test_pause: StdMutex::new(None),
                #[cfg(test)]
                steer_reply_test_pause: StdMutex::new(None),
                #[cfg(test)]
                steer_injection_test_pause: StdMutex::new(None),
                #[cfg(test)]
                result_published_test_pause: StdMutex::new(None),
            }),
        })
    }

    /// Tells `observer` of every live event of every session on `endpoint`.
    pub(crate) fn install_owner_snapshot_observer(
        &self,
        endpoint: &EndpointRef,
        observer: Arc<dyn crate::session_owner_door::SessionOwnerSnapshotObserver>,
    ) -> bool {
        self.inner.bindings.get(endpoint).is_some_and(|binding| {
            binding.owners.install_snapshot_observer(observer);
            true
        })
    }

    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    fn runtime_binding(
        &self,
        endpoint: &EndpointRef,
        operation_id: &OperationId,
        target: Option<SessionRef>,
    ) -> Result<(ProviderBindingIdentity, Arc<RuntimeBinding>), ConversationOperationFailure> {
        let binding = self.inner.bindings.get(endpoint).ok_or_else(|| {
            failure(
                ConversationOperationFailureKind::NotFound,
                ConversationOperationFailureStage::Binding,
                ProviderOperationEffect::None,
                "external provider binding was not found",
                operation_id.clone(),
                target.clone(),
            )
        })?;
        if binding.retirement.is_cancelled() {
            return Err(failure(
                ConversationOperationFailureKind::Unavailable,
                ConversationOperationFailureStage::Binding,
                ProviderOperationEffect::None,
                "external provider binding is retired",
                operation_id.clone(),
                target,
            ));
        }
        Ok((binding.identity.clone(), Arc::clone(binding)))
    }

    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    async fn prepare_operation(
        &self,
        deadline: router_clock::ClockInstant,
        operation_id: OperationId,
        operation_kind: ProviderOperationKind,
        binding: ProviderBindingIdentity,
        known_target: Option<&SessionRef>,
    ) -> Result<PreparedOperation, ConversationOperationFailure> {
        self.admit_operation(
            deadline,
            operation_id,
            operation_kind,
            binding,
            known_target,
            provider_admission_policy::AdmissionMode::HANDOFF,
        )
        .await
    }

    fn spawn_operation<F>(&self, operation_id: OperationId, live: Arc<LiveOperation>, operation: F)
    where
        F: std::future::Future<Output = ProviderOperationCompletion> + Send + 'static,
    {
        let inner = Arc::clone(&self.inner);
        self.inner.operation_tasks.spawn(async move {
            let completion = operation.await;
            inner.finish(operation_id, live, completion).await;
        });
    }

    fn spawn_operation_for_handoff<F>(
        &self,
        operation_id: OperationId,
        live: Arc<LiveOperation>,
        operation: F,
    ) where
        F: std::future::Future<Output = ProviderOperationCompletion> + Send + 'static,
    {
        let supervisor = self.clone();
        self.inner.operation_tasks.spawn(async move {
            supervisor
                .run_operation_for_handoff(operation_id, live, operation)
                .await;
        });
    }

    /// Like `spawn_operation` for a prompt: its session's turn ends only
    /// once the operation's settlement is recorded, so the session's line
    /// commits nothing that would see it unresolved (design note §13.1).
    #[expect(
        clippy::result_large_err,
        reason = "Keeps the existing typed operation failure returned by the command port."
    )]
    async fn inspect_record(
        &self,
        operation_id: &OperationId,
    ) -> Result<ProviderOperationRecord, ConversationOperationFailure> {
        self.inner
            .store
            .lock()
            .await
            .inspect(operation_id)
            .await
            .map_err(|_| unavailable_failure(operation_id.clone(), None))?
            .ok_or_else(|| {
                failure(
                    ConversationOperationFailureKind::NotFound,
                    ConversationOperationFailureStage::Settlement,
                    ProviderOperationEffect::None,
                    "the Router has no record of this operation ID",
                    operation_id.clone(),
                    None,
                )
            })
    }

    pub(crate) async fn retained_restore_settlement(
        &self,
        operation_id: &OperationId,
    ) -> Option<Result<ConversationOperationSettlement, ConversationOperationFailure>> {
        let live = self
            .inner
            .live_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .operations
            .get(operation_id)
            .cloned()?;
        live.wait_for_result().await
    }

    pub async fn shutdown(&self) -> Result<(), &'static str> {
        self.inner.central_registration_stop.cancel();
        let _cancel_operation_cleanup = self.inner.operation_cleanup_cancel.clone().drop_guard();
        for binding in self.inner.bindings.values() {
            binding.retirement.cancel();
        }
        for binding in self.inner.bindings.values() {
            let shutdown =
                router_clock::timeout(self.inner.clock.as_ref(), Duration::from_secs(10), async {
                    binding.owners.shutdown().await;
                    binding.connection.shutdown().await
                })
                .await
                .map_err(|_| "external provider runtime shutdown timed out")?;
            if matches!(shutdown, ConnectionShutdown::OwnerFailedToJoin) {
                return Err("external provider runtime owner failed to join");
            }
        }
        let drain_deadline = self
            .inner
            .clock
            .monotonic_now()
            .after(OPERATION_DRAIN_BUDGET);
        let operations = self
            .inner
            .live_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .custodians()
            .map(|(_, operation)| Arc::clone(operation))
            .collect::<Vec<_>>();
        self.inner.operation_tasks.close();
        router_clock::timeout_at(self.inner.clock.as_ref(), drain_deadline, async {
            for operation in operations {
                loop {
                    let changed = operation.changed.notified();
                    if !operation.holds_custody() {
                        break;
                    }
                    changed.await;
                }
            }
            // A terminal receipt can precede the tracked task's final release.
            self.inner.operation_tasks.wait().await;
        })
        .await
        .map_err(|_| "external provider operation drain timed out")
    }
}

enum PreparedOperation {
    Existing(ConversationOperationSnapshot),
    Admitted {
        snapshot: ConversationOperationSnapshot,
        live: Arc<LiveOperation>,
    },
}

impl SupervisorInner {
    fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }

    fn wake_operation_eligibility(&self, live: &LiveOperation) {
        if let Some(binding) = live.binding() {
            self.uncertainty.slot(binding).eligibility_changed();
        }
    }

    fn finish_late_write(&self, live: &LiveOperation, reason: CustodyEnd) {
        if live.finish_write(reason) {
            self.wake_operation_eligibility(live);
            self.live_operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .trim_results();
            self.completions
                .send_modify(|revision| *revision = revision.wrapping_add(1));
        }
    }

    async fn record_settings_catalog(
        &self,
        target: SessionRef,
        catalog: provider_session_machines::ProviderSettingsCatalog,
    ) {
        self.settings_catalogs.lock().await.insert(target, catalog);
    }

    /// Registers the settlement for retention before making it visible to waiters.
    async fn publish_result(
        &self,
        operation_id: OperationId,
        live: &LiveOperation,
        result: Result<ConversationOperationSettlement, ConversationOperationFailure>,
        retention: provider_operation_finish::Retention,
    ) {
        #[cfg(test)]
        let publication_pause = self
            .result_published_test_pause
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take_if(|(selected, _)| *selected == operation_id)
            .map(|(_, pause)| pause);
        // Waiters can read the result slot directly before a wake, so the
        // slot stays locked until the retention index and result agree.
        let mut result_slot = live.result.lock().await;
        {
            let mut operations = self
                .live_operations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            operations.retain_result(operation_id, retention);
            *result_slot = Some(result);
        }
        drop(result_slot);
        live.changed.notify_waiters();
        self.completions
            .send_modify(|revision| *revision = revision.wrapping_add(1));
        #[cfg(test)]
        if let Some(pause) = publication_pause {
            let _entered = pause.entered.send(());
            let _released = pause.release.await;
        }
    }
}

impl ExternalProviderSupervisor {
    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    fn retain_operation<T, F>(
        &self,
        operation_id: OperationId,
        target: Option<SessionRef>,
        operation: F,
    ) -> ProviderConversationFuture<'static, T>
    where
        T: Send + 'static,
        F: std::future::Future<Output = Result<T, ConversationOperationFailure>> + Send + 'static,
    {
        let (reply, result) = tokio::sync::oneshot::channel();
        self.inner.operation_tasks.spawn(async move {
            let _ = reply.send(operation.await);
        });
        Box::pin(async move {
            result.await.unwrap_or_else(|_| {
                Err(failure(
                    ConversationOperationFailureKind::Unavailable,
                    ConversationOperationFailureStage::Settlement,
                    ProviderOperationEffect::Unknown,
                    "provider operation owner stopped before returning admission",
                    operation_id,
                    target,
                ))
            })
        })
    }
}

fn existing_submission(
    operation: ConversationOperationSnapshot,
) -> ConversationOperationSubmission {
    ConversationOperationSubmission {
        admission: ConversationAdmissionState::Existing,
        operation,
    }
}

fn admitted_submission(
    operation: ConversationOperationSnapshot,
) -> ConversationOperationSubmission {
    ConversationOperationSubmission {
        admission: ConversationAdmissionState::Admitted,
        operation,
    }
}

fn unavailable_failure(
    operation_id: OperationId,
    target: Option<SessionRef>,
) -> ConversationOperationFailure {
    failure(
        ConversationOperationFailureKind::Unavailable,
        ConversationOperationFailureStage::Settlement,
        ProviderOperationEffect::None,
        "provider operation metadata is unavailable",
        operation_id,
        target,
    )
}

pub(crate) fn operation_store_deadline_failed(
    operation_id: OperationId,
    target: Option<SessionRef>,
    stage: ConversationOperationFailureStage,
    effect: ProviderOperationEffect,
) -> ConversationOperationFailure {
    failure(
        ConversationOperationFailureKind::Unavailable,
        stage,
        effect,
        "the store didn't respond in time",
        operation_id,
        target,
    )
}

fn snapshot_failure(
    operation_id: OperationId,
    message: &'static str,
) -> ConversationOperationFailure {
    failure(
        ConversationOperationFailureKind::ProtocolViolation,
        ConversationOperationFailureStage::Settlement,
        ProviderOperationEffect::Unknown,
        message,
        operation_id,
        None,
    )
}

#[expect(
    clippy::expect_used,
    reason = "A malformed fixed fixture must fail its test."
)]
pub(crate) fn failure(
    kind: ConversationOperationFailureKind,
    stage: ConversationOperationFailureStage,
    effect: ProviderOperationEffect,
    message: &str,
    operation_id: OperationId,
    target: Option<SessionRef>,
) -> ConversationOperationFailure {
    ConversationOperationFailure {
        kind,
        stage,
        effect,
        message: NonEmptyText::try_from(message.to_owned())
            .expect("provider failure message is valid"),
        operation_id: Some(operation_id),
        invalid_setting: None,
        provider_code: None,
        target,
        endpoint: None,
        availability: None,
    }
}

fn failure_with_provider_code(
    kind: ConversationOperationFailureKind,
    stage: ConversationOperationFailureStage,
    effect: ProviderOperationEffect,
    message: &'static str,
    operation_id: OperationId,
    target: Option<SessionRef>,
    provider_code: Option<i64>,
) -> ConversationOperationFailure {
    let mut operation_failure = failure(kind, stage, effect, message, operation_id, target);
    operation_failure.provider_code = provider_code;
    operation_failure
}

#[cfg(test)]
mod provider_delivery_submission;
#[cfg(test)]
#[path = "external_provider_supervisor/supervisor_test.rs"]
mod tests;
#[cfg(test)]
pub(crate) use provider_delivery_submission::ProviderPromptDispatch;
#[cfg(test)]
pub(crate) use tests::restore_recovery_tests::restore_recovery_fixture::{
    RestoreRig, wait_request,
};

#[cfg(test)]
#[path = "external_provider_supervisor/clock_injection_test.rs"]
mod clock_injection_tests;

#[cfg(test)]
#[path = "external_provider_supervisor/provider_operation_settlement_test.rs"]
mod checked_settlement_tests;
