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
    ProviderQueueOperationRegistry, SupervisorInner, UncertaintyCells, failure,
    provider_admission_policy,
};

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
        if let Some(entry) = self.inner.endpoints.get(endpoint) {
            entry.install_attachment(|hooks| hooks.work_roots = work_roots);
        }
    }

    pub(super) fn work_roots_for(
        &self,
        endpoint: &EndpointRef,
    ) -> crate::provider_session_setup::session_work_roots::ProviderWorkRoots {
        self.inner
            .endpoints
            .get(endpoint)
            .map(|binding| binding.work_roots())
            .unwrap_or_default()
    }

    /// The provider a binding runs, for checks made before anything reaches it.
    pub(super) fn provider_kind_for(
        &self,
        endpoint: &EndpointRef,
    ) -> Option<collaboration_protocol::ProviderKind> {
        self.inner
            .endpoints
            .get(endpoint)
            .map(|entry| entry.identity.runtime.provider)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn fixture_owner_door_slot(
        &self,
        endpoint: &EndpointRef,
    ) -> Option<&FixtureOwnerDoorSlot> {
        self.inner
            .endpoints
            .get(endpoint)
            .and_then(|entry| entry.single())
            .map(|door| &door.owner_door_slot)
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
            .for_session(target)
            .ok_or(crate::session_owner_door::OwnerDoorError::Unavailable)?;
        binding
            .owners
            .open(target.clone(), self.work_roots_for(&target.endpoint))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn owner_door(
        &self,
        endpoint: &EndpointRef,
    ) -> Option<Arc<crate::session_owner_door::SessionOwnerDoor>> {
        self.inner
            .endpoints
            .get(endpoint)
            .and_then(|entry| entry.live_doors().into_iter().next())
            .map(|door| door.owners.clone())
    }

    pub(crate) fn owner_session_snapshot(
        &self,
        target: &SessionRef,
    ) -> Option<provider_session_machines::session_owner::SessionSnapshot> {
        let owner = self.inner.for_session(target)?.owners.existing(target)?;
        let snapshot = owner.snapshots().borrow().clone();
        Some(snapshot)
    }

    pub(crate) fn has_binding(&self, endpoint: &EndpointRef) -> bool {
        self.inner.endpoints.contains_key(endpoint)
    }

    pub(crate) fn clock(&self) -> Arc<dyn router_clock::RuntimeClock> {
        self.inner.clock.clone()
    }

    pub(crate) async fn session_capabilities(
        &self,
        target: &SessionRef,
    ) -> Option<CapabilityReport> {
        let binding = self.inner.for_session(target)?;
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
        let owner = self.inner.for_session(target)?.owners.existing(target)?;
        owner.catalog().await
    }

    pub(crate) fn owner_session_activity(
        &self,
        target: &SessionRef,
    ) -> provider_session_machines::ProviderSessionActivity {
        use provider_session_machines::ProviderSessionActivity;
        self.owner_session_snapshot(target)
            .map_or(ProviderSessionActivity::NotLoaded, |snapshot| {
                snapshot.activity()
            })
    }

    pub(crate) async fn cancel_waiting_owner_inputs(&self) {
        for binding in self.inner.live_doors() {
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
        #[cfg(test)]
        let fixture_store = store.clone();
        let shared = Arc::new(switchboard_session_store::SharedSessionStore::new(store));
        let store: Arc<dyn switchboard_session_store_contracts::SessionStore> = shared.clone();
        let owner_hub = hub.unwrap_or_else(|| {
            Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
                clock.clone(),
                Arc::new(collaboration_service::StoreRegistrationScopeLookup::new(
                    shared,
                )),
            ))
        });
        let title_hub = Arc::clone(&owner_hub);
        let mut endpoints: HashMap<_, super::account_doors::EndpointEntry> =
            HashMap::with_capacity(bindings.len());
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
            if endpoints.contains_key(&endpoint) && binding.profile.is_none() {
                return Err("external provider endpoint binding must be unique");
            }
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
            let sequence = endpoints
                .get(&endpoint)
                .map(|entry| entry.owner_sequence())
                .unwrap_or_default();
            let modes = endpoints
                .get(&endpoint)
                .map(|entry| entry.requested_modes.clone())
                .unwrap_or_default();
            let runtime = super::account_doors::compose_door(
                binding,
                &clock,
                &store,
                &owner_hub,
                &mcp_tokens,
                sequence.clone(),
                modes,
            );
            runtime.owners.install_binding_permit(permit);
            match endpoints.entry(endpoint) {
                std::collections::hash_map::Entry::Occupied(entry) => {
                    entry.get().install_boot(runtime)?
                }
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(super::account_doors::EndpointEntry::new(runtime, sequence)?);
                }
            }
        }
        let supervisor = Self {
            inner: Arc::new(SupervisorInner {
                #[cfg(test)]
                fixture_store,
                endpoints,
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
                owner_hub,
                #[cfg(test)]
                catalog_lookup_pause: StdMutex::new(None),
                #[cfg(test)]
                catalog_writes: Default::default(),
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
        for binding in self.inner.live_doors() {
            binding.retirement.cancel();
        }
        for entry in self.inner.endpoints.values() {
            let shutdown = router_clock::timeout(
                self.inner.clock.as_ref(),
                Duration::from_secs(10),
                entry.shutdown(),
            )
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
