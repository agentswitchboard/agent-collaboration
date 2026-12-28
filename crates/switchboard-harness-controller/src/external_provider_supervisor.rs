//! Admission, execution and settlement for provider operations.

pub mod account_doors;
mod binding_reconciliation;
pub mod harness_connection;
mod managed_door_saves;
pub use managed_door_saves::ManagedDoorSaves;
#[cfg(any(test, feature = "test-support"))]
pub mod provider_admission_policy;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod provider_admission_policy;
pub use harness_connection::{
    ConnectionShutdown, ExternalProviderBinding, HarnessConnection, PromptRefusal,
    PromptSelectionRefusal,
};
#[cfg(any(test, feature = "test-support"))]
pub use harness_connection::{FixtureOwnerDoorSlot, HarnessConnectionTestSupport};
pub(crate) mod operation_failure_cause;
test_visible! { pub(crate) use operation_failure_cause::OperationFailureCause; }
mod provider_operation_admission;
mod provider_operation_index;
#[cfg(any(test, feature = "test-support"))]
pub use provider_operation_index::HeldResult;
test_visible! { pub(crate) use provider_operation_index::{LiveOperation, LiveOperations, UncertaintyCells}; }

#[cfg(any(test, feature = "test-support"))]
pub mod provider_operation_failure;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod provider_operation_failure;
#[cfg(any(test, feature = "test-support"))]
pub mod provider_operation_finish;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod provider_operation_finish;
mod provider_operation_handoff;
#[cfg(test)]
#[path = "external_provider_supervisor/provider_operation_property_test.rs"]
pub(crate) mod provider_operation_properties;
pub mod provider_owner_delivery;
pub use provider_owner_delivery::ExactTurnSteer;
#[cfg(any(test, feature = "test-support"))]
pub mod provider_owner_operations;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod provider_owner_operations;
#[cfg(any(test, feature = "test-support"))]
pub mod provider_owner_prompt;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod provider_owner_prompt;
pub use provider_owner_prompt::{OwnerPromptPlacement, SessionQueuePlan};
#[cfg(any(test, feature = "test-support"))]
pub mod provider_prompt_contents;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod provider_prompt_contents;
pub use provider_prompt_contents::{PromptBusyPolicy, ProviderPromptContentsRequest};
mod prompts_before_load;
mod provider_prompt_session_load;
pub use provider_prompt_session_load::{PromptSessionLoadFailure, PromptSessionLoader};
mod provider_conversation_backend;
mod provider_conversation_create;
#[cfg(any(test, feature = "test-support"))]
pub mod provider_create_result;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod provider_create_result;
mod provider_fork;
mod recording_wait_notice;
pub mod supervisor_builder;
#[cfg(any(test, feature = "test-support"))]
pub use provider_create_result::provider_create_failure;
mod provider_session_inspection;
mod session_load_turns;
pub use session_load_turns::{SessionLoadEnd, SessionLoadTurn};
mod provider_session_lifecycle;
#[cfg(any(test, feature = "test-support"))]
pub mod provider_session_scratch;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod provider_session_scratch;
pub use provider_session_scratch::PrepareProviderScratch;
mod client_settings;
pub mod provider_settings_control;
pub mod restore_failure_text;
mod session_client;
#[cfg(any(test, feature = "test-support"))]
pub use provider_settings_control::snapshot_settings;
#[cfg(any(test, feature = "test-support"))]
pub mod supervisor_test_pauses;
test_visible! { pub(crate) use provider_operation_failure::runtime_failure; }
use provider_operation_failure::{admission_failure, create_failure, invalid_setting_failure};

use crate::provider_operation_custody::CustodyEnd;
use crate::provider_operation_settlement::{
    ProviderOperationCompletion, effective_settings, optional_message_text,
    provider_applied_setting, provider_failed_setting, provider_session_record,
};
use crate::provider_queue_operation_registry::ProviderQueueOperationRegistry;
use crate::provider_session_setup::BindingSessionSetup;

use collaboration_contracts::ProviderConversationFuture;
use collaboration_contracts::ProviderSessionInspectFuture;
use collaboration_contracts::ProviderSettingsFuture;
use collaboration_contracts::SessionTokenAtCreation;
use collaboration_protocol::{
    ConversationAdmissionState, ConversationBindingIdentity, ConversationCancelRequest,
    ConversationCloseRequest, ConversationLoadRequest, ConversationOperationFailure,
    ConversationOperationFailureKind, ConversationOperationFailureStage,
    ConversationOperationReconcileRequest, ConversationOperationSettlement,
    ConversationOperationShowRequest, ConversationOperationSnapshot,
    ConversationOperationSubmission, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, ConversationOperationWaitResult,
    ConversationOutputUnavailableReason, ConversationPromptRequest, ConversationResumeRequest,
    EndpointRef, NonEmptyText, OperationId, ProviderBindingIdentity, ProviderIdentity,
    ProviderOperationEffect, ProviderOperationKind, ProviderOperationStage,
    ProviderReconciliationState, ProviderSessionInspectRequest, ProviderSettingsAcceptRequest,
    ProviderSettingsSetRequest, SessionRef,
};
#[cfg(any(test, feature = "test-support"))]
pub use provider_settings_control::{failure as settings_failure, setting_outcome_unknown};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};
use switchboard_session_store_contracts::ProviderOperationAdmission;
use switchboard_session_store_contracts::ProviderOperationAdmissionResult;
use switchboard_session_store_contracts::ProviderOperationRecord;
use switchboard_session_store_contracts::SessionStore;
use switchboard_session_store_contracts::conversation_operation_snapshot as snapshot_from_record;
use tokio::sync::Mutex;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

test_visible! {
    pub(crate) const MAX_RETAINED_SETTLEMENTS: usize = 256;
}
test_visible! {
    pub(crate) const OPERATION_DRAIN_BUDGET: Duration = Duration::from_secs(10);
}
// Covers the door's 10 seconds for agent replies and the connection stop. Saves have no deadline.
const ENDPOINT_SHUTDOWN_BUDGET: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct ExternalProviderSupervisor {
    inner: Arc<SupervisorInner>,
}

test_visible! {
    pub(crate) struct SupervisorInner {
        pub endpoints: HashMap<EndpointRef, account_doors::EndpointEntry>,
        pub store: Arc<dyn SessionStore>,
        pub clock: Arc<dyn router_clock::RuntimeClock>,
        pub(crate) authority: Arc<dyn controller_ports::FullAccessGuardPort>,
        pub(crate) titles: Arc<dyn controller_ports::SessionTitleSinkPort>,
        pub(crate) owner_human_id: std::sync::OnceLock<message_board::HumanId>,
        pub(crate) central_registration_stop: CancellationToken,
        pub(crate) session_token_at_creation: Arc<dyn SessionTokenAtCreation>,
        pub(crate) mcp_tokens: Option<crate::session_mcp_token_port::TokenCustody>,
        pub live_operations: Arc<StdMutex<LiveOperations>>,
        pub(crate) operation_tasks: TaskTracker,
        pub(crate) operation_cleanup_cancel: tokio_util::sync::CancellationToken,
        /// Each binding's unknown outcomes: the one place admission asks whether an earlier send's outcome is unknown.
        pub uncertainty: UncertaintyCells,
        /// Wakes schedulers on publication and retention when custody ends.
        pub(crate) completions: tokio::sync::watch::Sender<u64>,
        pub(crate) queued_operations: ProviderQueueOperationRegistry,
        pub(crate) prompt_session_loader:
            std::sync::OnceLock<Arc<dyn provider_prompt_session_load::PromptSessionLoader>>,
        pub(crate) prompts_before_load: prompts_before_load::PromptsBeforeLoad,
        pub(crate) session_load_turns: session_load_turns::SessionLoadTurns,
        pub(crate) prepare_scratch: Option<PrepareProviderScratch>,
        pub(crate) latest_catalogs: Arc<StdMutex<HashMap<EndpointRef, provider_session_machines::ProviderSettingsCatalog>>>,
        pub settings_catalogs:
            Arc<Mutex<HashMap<SessionRef, provider_session_machines::ProviderSettingsCatalog>>>,
        pub started_at_ms: i64,
        pub(crate) owner_hub: Arc<switchboard_session_events::ProviderSessionEventHub>,
        #[cfg(any(test, feature = "test-support"))]
        pub catalog_lookup_pause: StdMutex<Option<AdmissionTestPause>>,
        #[cfg(any(test, feature = "test-support"))]
        pub catalog_writes: std::sync::atomic::AtomicUsize,
        #[cfg(any(test, feature = "test-support"))]
        pub admission_test_pause: StdMutex<Option<AdmissionTestPause>>,
        #[cfg(any(test, feature = "test-support"))]
        pub admission_before_reservation_test_pause: StdMutex<Option<AdmissionTestPause>>,
        #[cfg(any(test, feature = "test-support"))]
        pub before_owner_prompt_test_pause: StdMutex<Option<(OperationId, AdmissionTestPause)>>,
        #[cfg(any(test, feature = "test-support"))]
        pub reconcile_test_pause: StdMutex<
            Option<(
                supervisor_test_pauses::ReconcilePausePoint,
                AdmissionTestPause,
            )>,
        >,
        #[cfg(any(test, feature = "test-support"))]
        pub dispatch_mark_test_pause: StdMutex<Option<AdmissionTestPause>>,
        #[cfg(any(test, feature = "test-support"))]
        pub cancel_admission_test_pause: StdMutex<Option<AdmissionTestPause>>,
        /// Pauses the next steer after its injection reply, before reading the joined turn's approver.
        #[cfg(any(test, feature = "test-support"))]
        pub steer_reply_test_pause: StdMutex<Option<AdmissionTestPause>>,
        /// Pauses the next steer with its approver records pinned, before injection is sent.
        #[cfg(any(test, feature = "test-support"))]
        pub steer_injection_test_pause: StdMutex<Option<AdmissionTestPause>>,
        /// Pauses one operation after its result is visible and waiters are notified.
        #[cfg(any(test, feature = "test-support"))]
        pub result_published_test_pause: StdMutex<Option<(OperationId, AdmissionTestPause)>>,
    }
}

#[cfg(any(test, feature = "test-support"))]
pub struct AdmissionTestPause {
    pub entered: tokio::sync::oneshot::Sender<()>,
    pub release: tokio::sync::oneshot::Receiver<()>,
}

pub struct RuntimeBinding {
    pub(crate) profile: Option<Arc<dyn account_doors::DoorProfile>>,
    pub(crate) install_approval: harness_connection::InstallApproval,
    pub(crate) identity: ProviderBindingIdentity,
    pub connection: Arc<dyn HarnessConnection>,
    pub retirement: CancellationToken,
    pub(crate) session_setup: Arc<BindingSessionSetup>,
    pub(crate) approval_installed: std::sync::OnceLock<()>,
    #[cfg(any(test, feature = "test-support"))]
    pub observers_installed: std::sync::atomic::AtomicUsize,
    #[cfg(not(any(test, feature = "test-support")))]
    pub(crate) observers_installed: std::sync::atomic::AtomicUsize,
    #[cfg(any(test, feature = "test-support"))]
    pub owner_door_slot: FixtureOwnerDoorSlot,
    pub owners: Arc<crate::session_owner_door::SessionOwnerDoor>,
}

impl ExternalProviderSupervisor {
    /// Tells `observer` of every live event of every session on `endpoint`.
    pub fn install_owner_snapshot_observer(
        &self,
        endpoint: &EndpointRef,
        observer: Arc<dyn crate::session_owner_door::SessionOwnerSnapshotObserver>,
    ) -> bool {
        self.inner.endpoints.get(endpoint).is_some_and(|entry| {
            entry.install_attachment(|hooks| hooks.snapshot_observers.push(observer));
            true
        })
    }

    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    pub(crate) fn endpoint_identity(
        &self,
        endpoint: &EndpointRef,
        operation: &OperationId,
    ) -> Result<&account_doors::EndpointEntry, ConversationOperationFailure> {
        let entry = self.inner.endpoints.get(endpoint).ok_or_else(|| {
            failure(
                ConversationOperationFailureKind::NotFound,
                ConversationOperationFailureStage::Binding,
                ProviderOperationEffect::None,
                "external provider binding was not found",
                operation.clone(),
                None,
            )
        })?;
        if !entry.is_active() {
            let message = entry.pool().map_or_else(
                || "external provider binding is retired".to_owned(),
                |pool| pool.retired_message(),
            );
            return Err(failure(
                ConversationOperationFailureKind::Unavailable,
                ConversationOperationFailureStage::Binding,
                ProviderOperationEffect::None,
                &message,
                operation.clone(),
                None,
            ));
        }
        Ok(entry)
    }

    #[expect(clippy::result_large_err, reason = "Retain the typed binding refusal")]
    fn runtime_binding(
        &self,
        endpoint: &EndpointRef,
        operation_id: &OperationId,
        target: Option<SessionRef>,
    ) -> Result<(ProviderBindingIdentity, Arc<RuntimeBinding>), ConversationOperationFailure> {
        let session = target
            .as_ref()
            .filter(|session| &session.endpoint == endpoint && self.has_binding(endpoint))
            .ok_or_else(|| {
                failure(
                    ConversationOperationFailureKind::NotFound,
                    ConversationOperationFailureStage::Binding,
                    ProviderOperationEffect::None,
                    "external provider binding was not found",
                    operation_id.clone(),
                    target.clone(),
                )
            })?;
        let binding = self
            .inner
            .for_session(session)
            .filter(|binding| !binding.retirement.is_cancelled())
            .ok_or_else(|| {
                failure(
                    ConversationOperationFailureKind::Unavailable,
                    ConversationOperationFailureStage::Binding,
                    ProviderOperationEffect::None,
                    "external provider binding is retired",
                    operation_id.clone(),
                    target,
                )
            })?;
        Ok((binding.identity.clone(), binding))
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

    pub async fn retained_restore_settlement(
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
}

test_visible! {
    pub(crate) enum PreparedOperation {
        Existing(ConversationOperationSnapshot),
        Admitted {
            snapshot: ConversationOperationSnapshot,
            live: Arc<LiveOperation>,
        },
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

pub fn unavailable_failure(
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

pub fn operation_store_deadline_failed(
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
pub fn failure(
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

impl SupervisorInner {
    pub fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }

    pub(crate) fn revoke_session_mcp_token(&self, session: &SessionRef) {
        if let Some(tokens) = &self.mcp_tokens {
            crate::session_access_log::access_revoked(
                &session.session_id,
                crate::session_access_log::AccessEnd::EndedByCentral,
                tokens.revoke_session(session),
                &self.central_registration_stop,
            );
        }
    }

    pub(crate) fn wake_operation_eligibility(&self, live: &LiveOperation) {
        if let Some(binding) = live.binding() {
            self.uncertainty.slot(binding).eligibility_changed();
        }
    }

    pub(crate) fn finish_late_write(&self, live: &LiveOperation, reason: CustodyEnd) {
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

    pub(crate) async fn record_settings_catalog(
        &self,
        target: SessionRef,
        catalog: provider_session_machines::ProviderSettingsCatalog,
    ) {
        self.latest_catalogs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(target.endpoint.clone(), catalog.clone());
        self.settings_catalogs
            .lock()
            .await
            .insert(target.clone(), catalog);

        #[cfg(any(test, feature = "test-support"))]
        self.catalog_writes
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Registers the settlement for retention before making it visible to waiters.
    pub async fn publish_result(
        &self,
        operation_id: OperationId,
        live: &LiveOperation,
        result: Result<ConversationOperationSettlement, ConversationOperationFailure>,
        retention: provider_operation_finish::Retention,
    ) {
        #[cfg(any(test, feature = "test-support"))]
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
        #[cfg(any(test, feature = "test-support"))]
        if let Some(pause) = publication_pause {
            let _entered = pause.entered.send(());
            let _released = pause.release.await;
        }
    }
}

pub mod controller_ports;
#[cfg(test)]
#[path = "external_provider_supervisor/controller_test_binding.rs"]
mod tests;

impl ExternalProviderSupervisor {
    pub fn active_identity(&self, id: &EndpointRef) -> Option<&ProviderBindingIdentity> {
        self.inner
            .endpoints
            .get(id)
            .filter(|e| e.is_active())
            .map(|e| &e.identity)
    }
}

#[cfg(any(test, feature = "test-support"))]
mod supervisor_test_access;
