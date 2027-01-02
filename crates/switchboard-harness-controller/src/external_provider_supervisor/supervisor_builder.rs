//! Construction, shutdown, and accessor wiring for `ExternalProviderSupervisor`.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex},
};

use collaboration_contracts::SessionTokenAtCreation;
#[cfg(any(test, feature = "test-support"))]
use collaboration_protocol::ProviderBindingIdentity;
use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, EndpointRef, OperationId, ProviderOperationEffect,
    ProviderOperationKind, SessionRef,
};

use provider_session_machines::session_owner::SessionSnapshot;
use provider_session_machines::session_turn_machine::{SessionTurn, TurnId};
use session_event_model::CapabilityReport;

use tokio::sync::Mutex;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

#[cfg(any(test, feature = "test-support"))]
use super::FixtureOwnerDoorSlot;
use super::{
    ConnectionShutdown, ENDPOINT_SHUTDOWN_BUDGET, ExternalProviderBinding,
    ExternalProviderSupervisor, LiveOperations, OPERATION_DRAIN_BUDGET, PrepareProviderScratch,
    ProviderConversationFuture, ProviderQueueOperationRegistry, SupervisorInner, UncertaintyCells,
    failure, provider_admission_policy,
};

impl ExternalProviderSupervisor {
    pub fn queued_operation_registry(&self) -> &ProviderQueueOperationRegistry {
        &self.inner.queued_operations
    }

    /// Sets the work-roots rule sessions on `endpoint` start with (D1 R18);
    /// the binding keeps it, so every path that restores one of its
    /// sessions rebuilds the same roots.
    pub fn set_work_roots(
        &self,
        endpoint: &EndpointRef,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    ) {
        if let Some(entry) = self.inner.endpoints.get(endpoint) {
            entry.install_attachment(|hooks| hooks.work_roots = work_roots);
        }
    }

    test_visible! {
        pub(crate) fn work_roots_for(
            &self,
            endpoint: &EndpointRef,
        ) -> crate::provider_session_setup::session_work_roots::ProviderWorkRoots {
            self.inner
                .endpoints
                .get(endpoint)
                .map(|binding| binding.work_roots())
                .unwrap_or_default()
        }
    }

    /// The provider a binding runs, for checks made before anything reaches it.
    pub(crate) fn provider_kind_for(
        &self,
        endpoint: &EndpointRef,
    ) -> Option<collaboration_protocol::ProviderKind> {
        self.inner
            .endpoints
            .get(endpoint)
            .map(|entry| entry.identity.runtime.provider)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture_owner_door_slot(&self, endpoint: &EndpointRef) -> Option<&FixtureOwnerDoorSlot> {
        self.inner
            .endpoints
            .get(endpoint)
            .and_then(|entry| entry.single())
            .map(|door| &door.owner_door_slot)
    }

    pub fn session_owner_for(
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
    pub fn owner_door(
        &self,
        endpoint: &EndpointRef,
    ) -> Option<Arc<crate::session_owner_door::SessionOwnerDoor>> {
        self.inner
            .endpoints
            .get(endpoint)
            .and_then(|entry| entry.live_doors().into_iter().next())
            .map(|door| door.owners.clone())
    }

    pub fn session_snapshots_for_id(
        &self,
        session_id: collaboration_protocol::SessionId,
    ) -> impl Iterator<
        Item = (
            SessionRef,
            tokio::sync::watch::Receiver<provider_session_machines::session_owner::SessionSnapshot>,
            provider_session_machines::session_owner::SessionSnapshot,
        ),
    > {
        self.inner
            .live_doors()
            .into_iter()
            .filter_map(move |binding| {
                let target = SessionRef {
                    endpoint: binding.identity.endpoint.clone(),
                    session_id: session_id.clone(),
                };
                let snapshots = binding.owners.existing(&target)?.snapshots();
                let snapshot = snapshots.borrow().clone();
                Some((target, snapshots, snapshot))
            })
    }

    /// Subscribe to the existing owner on the target's pinned door without opening a session.
    pub fn owner_session_snapshots(
        &self,
        target: &SessionRef,
    ) -> Option<tokio::sync::watch::Receiver<SessionSnapshot>> {
        Some(
            self.inner
                .for_session(target)?
                .owners
                .existing(target)?
                .snapshots(),
        )
    }

    pub fn owner_session_snapshot(&self, target: &SessionRef) -> Option<SessionSnapshot> {
        Some(self.owner_session_snapshots(target)?.borrow().clone())
    }

    /// Observe the existing owner until this turn leaves the snapshot or the owner closes.
    pub fn wait_for_turn_settled(
        &self,
        target: &SessionRef,
        ended: TurnId,
    ) -> Option<std::pin::Pin<Box<dyn Future<Output = ()> + Send + 'static>>> {
        let mut snapshots = self.owner_session_snapshots(target)?;
        Some(Box::pin(async move {
            let _ = snapshots
                .wait_for(|snapshot| {
                    !matches!(
                        snapshot.turn,
                        SessionTurn::Running { turn } | SessionTurn::Cancelling { turn }
                            if turn == ended
                    )
                })
                .await;
        }))
    }

    pub fn has_binding(&self, endpoint: &EndpointRef) -> bool {
        self.inner.endpoints.contains_key(endpoint)
    }

    pub fn clock(&self) -> Arc<dyn router_clock::RuntimeClock> {
        self.inner.clock.clone()
    }

    pub async fn supports_compaction(&self, target: &SessionRef) -> bool {
        let Some(binding) = self.inner.for_session(target) else {
            return false;
        };
        binding
            .connection
            .prepare_prompt(
                session_event_model::ProviderTurnInput::Compact,
                self.observed_capabilities(target),
            )
            .await
            .is_ok()
    }

    pub async fn session_capabilities(&self, target: &SessionRef) -> Option<CapabilityReport> {
        let binding = self.inner.for_session(target)?;
        let observed = self.observed_capabilities(target);
        Some(binding.connection.capabilities(observed).await)
    }

    pub(crate) fn observed_capabilities(&self, target: &SessionRef) -> Option<CapabilityReport> {
        self.owner_session_snapshot(target)?.projection.capabilities
    }

    pub(crate) async fn owner_session_catalog(
        &self,
        target: &SessionRef,
    ) -> Option<provider_session_machines::ProviderSettingsCatalog> {
        let owner = self.inner.for_session(target)?.owners.existing(target)?;
        owner.catalog().await
    }

    pub fn owner_session_activity(
        &self,
        target: &SessionRef,
    ) -> provider_session_machines::ProviderSessionActivity {
        use provider_session_machines::ProviderSessionActivity;
        self.owner_session_snapshot(target)
            .map_or(ProviderSessionActivity::NotLoaded, |snapshot| {
                snapshot.activity()
            })
    }

    pub async fn cancel_waiting_owner_inputs(&self) {
        for binding in self.inner.live_doors() {
            binding.owners.cancel_waiting_inputs().await;
        }
    }

    /// Records `operation_id` as an unknown outcome on its binding's
    /// uncertainty cell, as its live owner or the start-up seed would.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn record_unknown_for_test(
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

    pub async fn shutdown(&self) -> Result<(), &'static str> {
        self.shutdown_with_stop_now(&CancellationToken::new()).await
    }

    pub async fn shutdown_with_stop_now(
        &self,
        stop_now: &CancellationToken,
    ) -> Result<(), &'static str> {
        self.inner.central_registration_stop.cancel();
        if let Some(tokens) = &self.inner.mcp_tokens {
            tokens.revoke_all();
        }
        let _cancel_operation_cleanup = self.inner.operation_cleanup_cancel.clone().drop_guard();
        for binding in self.inner.live_doors() {
            binding.retirement.cancel();
        }
        let shutdowns = self.inner.endpoints.values().map(|entry| {
            router_clock::timeout(
                self.inner.clock.as_ref(),
                ENDPOINT_SHUTDOWN_BUDGET,
                entry.finish_agent_work(),
            )
        });
        let endpoint_error = futures_util::future::join_all(shutdowns)
            .await
            .into_iter()
            .find_map(|result| match result {
                Ok(ConnectionShutdown::Stopped) => None,
                Ok(ConnectionShutdown::OwnerFailedToJoin) => {
                    Some("external provider runtime owner failed to join")
                }
                Err(_) => Some("external provider runtime shutdown timed out"),
            });
        // A timed-out agent can still have accepted records waiting for the writer.
        futures_util::future::join_all(
            self.inner
                .endpoints
                .values()
                .map(|entry| entry.finish_saves(stop_now)),
        )
        .await;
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
        let drain = router_clock::timeout_at(self.inner.clock.as_ref(), drain_deadline, async {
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
        .map_err(|_| "external provider operation drain timed out");
        endpoint_error.map_or(drain, Err)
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

pub struct ExternalProviderSupervisorBuilder {
    pub bindings: Vec<ExternalProviderBinding>,
    pub store: Arc<dyn super::SessionStore>,
    pub owner_hub: Arc<switchboard_session_events::ProviderSessionEventHub>,
    pub prepare_scratch: Option<PrepareProviderScratch>,
    pub clock: Arc<dyn router_clock::RuntimeClock>,
    pub session_token_at_creation: Arc<dyn SessionTokenAtCreation>,
    pub mcp_tokens: Option<crate::session_mcp_token_port::TokenCustody>,
    pub authority: Arc<dyn super::controller_ports::FullAccessGuardPort>,
    pub titles: Arc<dyn super::controller_ports::SessionTitleSinkPort>,
    pub central_registration_stop: CancellationToken,
    pub operation_tasks: TaskTracker,
}
impl ExternalProviderSupervisorBuilder {
    pub fn build(
        self,
    ) -> Result<
        (
            ExternalProviderSupervisor,
            super::controller_ports::StartIntake,
        ),
        &'static str,
    > {
        let Self {
            bindings,
            store,
            owner_hub,
            prepare_scratch,
            clock,
            session_token_at_creation,
            mcp_tokens,
            authority,
            titles,
            central_registration_stop,
            operation_tasks,
        } = self;
        let started_at_ms = clock.utc_now().timestamp_millis();
        let queued_operations = ProviderQueueOperationRegistry::new(clock.clone());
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
        let side_questions = super::side_questions::Questions::default();
        let recover_forks: Arc<super::account_doors::AttachDoorHook> = {
            let tasks = operation_tasks.clone();
            let store = store.clone();
            let questions = side_questions.clone();
            Arc::new(move |door| questions.recover_on_attach(&tasks, store.clone(), door))
        };
        for mut binding in bindings {
            let endpoint = binding.identity.endpoint.clone();
            if endpoints.contains_key(&endpoint) && binding.boot.is_none() {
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
            let boot = binding.boot.take();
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
                    entry.get().install_boot(runtime, boot)?
                }
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(super::account_doors::EndpointEntry::new(
                        runtime,
                        sequence,
                        boot,
                        recover_forks.clone(),
                    )?);
                }
            }
        }
        let supervisor = ExternalProviderSupervisor {
            inner: Arc::new(SupervisorInner {
                endpoints,
                store,
                clock,
                authority,
                titles,
                owner_human_id: std::sync::OnceLock::new(),
                central_registration_stop,
                session_token_at_creation,
                mcp_tokens,
                live_operations,
                operation_tasks,
                operation_cleanup_cancel: tokio_util::sync::CancellationToken::new(),
                uncertainty,
                completions,
                queued_operations,
                prompt_session_loader: std::sync::OnceLock::new(),
                prompts_before_load: Default::default(),
                side_questions,
                session_load_turns: Default::default(),
                prepare_scratch,
                latest_catalogs: Default::default(),
                settings_catalogs,
                started_at_ms,
                owner_hub,
                #[cfg(any(test, feature = "test-support"))]
                catalog_lookup_pause: StdMutex::new(None),
                #[cfg(any(test, feature = "test-support"))]
                catalog_writes: Default::default(),
                #[cfg(any(test, feature = "test-support"))]
                admission_test_pause: StdMutex::new(None),
                #[cfg(any(test, feature = "test-support"))]
                admission_before_reservation_test_pause: StdMutex::new(None),
                #[cfg(any(test, feature = "test-support"))]
                before_owner_prompt_test_pause: StdMutex::new(None),
                #[cfg(any(test, feature = "test-support"))]
                reconcile_test_pause: StdMutex::new(None),
                #[cfg(any(test, feature = "test-support"))]
                dispatch_mark_test_pause: StdMutex::new(None),
                #[cfg(any(test, feature = "test-support"))]
                cancel_admission_test_pause: StdMutex::new(None),
                #[cfg(any(test, feature = "test-support"))]
                steer_reply_test_pause: StdMutex::new(None),
                #[cfg(any(test, feature = "test-support"))]
                steer_injection_test_pause: StdMutex::new(None),
                #[cfg(any(test, feature = "test-support"))]
                result_published_test_pause: StdMutex::new(None),
            }),
        };
        for door in supervisor.inner.live_doors() {
            recover_forks(&door);
        }
        supervisor.observe_client_catalogs();
        Ok((
            supervisor.clone(),
            super::controller_ports::StartIntake(supervisor),
        ))
    }
}
