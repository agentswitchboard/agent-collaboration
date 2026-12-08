//! Construction, shutdown, and accessor wiring for `ExternalProviderSupervisor`.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};

use collaboration_contracts::SessionTokenAtCreation;
#[cfg(test)]
use collaboration_protocol::ProviderBindingIdentity;
use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, EndpointRef, OperationId, ProviderOperationEffect,
    ProviderOperationKind, SessionRef,
};
use collaboration_service::SessionMcpTokenRegistry;
use session_event_model::CapabilityReport;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

#[cfg(any(test, feature = "test-support"))]
use super::FixtureOwnerDoorSlot;
use super::{
    ConnectionShutdown, ExternalProviderBinding, ExternalProviderSupervisor, LiveOperations,
    OPERATION_DRAIN_BUDGET, PrepareProviderScratch, ProviderConversationFuture,
    ProviderQueueOperationRegistry, RuntimeBinding, SupervisorInner, UncertaintyCells, failure,
    provider_admission_policy,
};
use crate::provider_session_setup::BindingSessionSetup;

impl ExternalProviderSupervisor {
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

    pub(super) fn work_roots_for(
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
    pub(super) fn provider_kind_for(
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

    pub(super) fn owner_door(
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

    pub(super) fn observed_capabilities(&self, target: &SessionRef) -> Option<CapabilityReport> {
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
    pub(crate) fn enable_unregistered_create_for_test(&self) {
        self.inner
            .allow_unregistered_create_for_test
            .store(true, std::sync::atomic::Ordering::Release);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn new_with_hub(
        bindings: Vec<ExternalProviderBinding>,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
        prepare_scratch: Option<PrepareProviderScratch>,
        clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> Result<Self, &'static str> {
        let mcp_tokens = Arc::new(SessionMcpTokenRegistry::new());
        let supervisor =
            Self::new_with_mcp_tokens(bindings, store, hub, prepare_scratch, clock, mcp_tokens)?;
        supervisor.enable_unregistered_create_for_test();
        Ok(supervisor)
    }

    pub(crate) fn new_with_mcp_tokens(
        bindings: Vec<ExternalProviderBinding>,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
        prepare_scratch: Option<PrepareProviderScratch>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        mcp_tokens: Arc<SessionMcpTokenRegistry>,
    ) -> Result<Self, &'static str> {
        let session_token_at_creation: Arc<dyn SessionTokenAtCreation> = mcp_tokens.clone();
        Self::build(
            bindings,
            store,
            hub,
            prepare_scratch,
            clock,
            session_token_at_creation,
            Some(mcp_tokens),
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_session_tokens(
        bindings: Vec<ExternalProviderBinding>,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
        prepare_scratch: Option<PrepareProviderScratch>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        session_token_at_creation: Arc<dyn SessionTokenAtCreation>,
    ) -> Result<Self, &'static str> {
        let supervisor = Self::build(
            bindings,
            store,
            hub,
            prepare_scratch,
            clock,
            session_token_at_creation,
            None,
        )?;
        supervisor.enable_unregistered_create_for_test();
        Ok(supervisor)
    }

    fn build(
        bindings: Vec<ExternalProviderBinding>,
        store: Arc<Mutex<ProviderOperationStore>>,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
        prepare_scratch: Option<PrepareProviderScratch>,
        clock: Arc<dyn router_clock::RuntimeClock>,
        session_token_at_creation: Arc<dyn SessionTokenAtCreation>,
        mcp_tokens: Option<Arc<SessionMcpTokenRegistry>>,
    ) -> Result<Self, &'static str> {
        let started_at_ms = clock.utc_now().timestamp_millis();
        let queued_operations = ProviderQueueOperationRegistry::new(clock.clone());
        let owner_hub = hub.unwrap_or_else(|| {
            Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
                Arc::clone(&store),
                clock.clone(),
            ))
        });
        let title_hub = Arc::clone(&owner_hub);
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
        let supervisor = Self {
            inner: Arc::new(SupervisorInner {
                bindings: runtimes,
                store,
                clock,
                central_start_admission: Arc::default(),
                title_producer: std::sync::OnceLock::new(),
                owner_human_id: std::sync::OnceLock::new(),
                central_registration_stop: CancellationToken::new(),
                session_token_at_creation,
                mcp_tokens,
                live_operations,
                operation_tasks: TaskTracker::new(),
                operation_cleanup_cancel: tokio_util::sync::CancellationToken::new(),
                uncertainty,
                completions,
                queued_operations,
                prepare_scratch,
                settings_catalogs,
                started_at_ms,
                #[cfg(any(test, feature = "test-support"))]
                allow_unregistered_create_for_test: std::sync::atomic::AtomicBool::new(false),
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
        };
        supervisor.forward_session_titles_from(&title_hub);
        Ok(supervisor)
    }

    pub async fn shutdown(&self) -> Result<(), &'static str> {
        self.inner.central_registration_stop.cancel();
        if let Some(tokens) = &self.inner.mcp_tokens {
            tokens.revoke_all();
        }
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

    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    pub(super) fn retain_operation<T, F>(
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
