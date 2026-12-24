//! Host-owned admission and settlement for external ACP provider operations.

mod account_doors;
mod claude_create_settlement;
mod claude_managed_doors;
pub(crate) use claude_managed_doors::{ClaudeManagedBoot, ClaudeWorkerStarter};
mod binding_reconciliation;
mod harness_connection;
pub(crate) use harness_connection::{AccountDoorStarter, ProfileLaunch, StartedAccountDoor};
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
#[cfg(any(test, feature = "test-support"))]
pub use provider_notice_delivery::provider_approval_notice_delivery::NoticeDeliveryPauses;
pub(crate) use provider_notice_delivery::provider_approval_notice_delivery::{
    NoticeCredentials, single_notice_prompt,
};
pub(crate) use provider_owner_delivery::ExactTurnSteer;
mod provider_owner_operations;
mod provider_owner_prompt;
pub(crate) use provider_owner_prompt::{OwnerPromptPlacement, SessionQueuePlan};
mod provider_prompt_contents;
pub use provider_prompt_contents::{PromptBusyPolicy, ProviderPromptContentsRequest};
mod central_registration_composition;
mod provider_conversation_backend;
mod provider_conversation_create;
mod provider_create_result;
mod provider_remote_create;
mod supervisor_builder;
#[cfg(any(test, feature = "test-support"))]
pub(crate) use provider_create_result::provider_create_failure;
mod provider_full_access_guard;
mod provider_session_inspection;
mod provider_session_lifecycle;
mod provider_session_scratch;
mod provider_session_title_forwarding;
pub(crate) use provider_session_scratch::PrepareProviderScratch;
mod provider_settings_control;
pub(crate) mod restore_failure_text;
#[cfg(test)]
pub(crate) use provider_settings_control::snapshot_settings;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod supervisor_named_points;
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
    ProviderSettingsAcceptRequest, ProviderSettingsSetRequest, SessionRef,
};
#[cfg(test)]
pub(crate) use provider_settings_control::{failure as settings_failure, setting_outcome_unknown};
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

const MAX_RETAINED_SETTLEMENTS: usize = 256;
const OPERATION_DRAIN_BUDGET: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct ExternalProviderSupervisor {
    inner: Arc<SupervisorInner>,
}

struct SupervisorInner {
    endpoints: HashMap<EndpointRef, account_doors::EndpointEntry>,
    store: Arc<dyn SessionStore>,
    #[cfg(test)]
    fixture_store: Arc<Mutex<switchboard_session_store::ProviderOperationStore>>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    central_start_admission:
        Arc<std::sync::OnceLock<switchboard_session_registration::ProviderSessionRegistration>>,
    /// Sends registered sessions' provider titles to Central once Central
    /// registration starts (`sessions/DEL-22`).
    title_producer: std::sync::OnceLock<switchboard_session_registration::SessionTitleProducer>,
    owner_human_id: std::sync::OnceLock<message_board::HumanId>,
    central_registration_stop: CancellationToken,
    session_token_at_creation: Arc<dyn SessionTokenAtCreation>,
    mcp_tokens: Option<Arc<collaboration_service::SessionMcpTokenRegistry>>,
    live_operations: Arc<StdMutex<LiveOperations>>,
    operation_tasks: TaskTracker,
    operation_cleanup_cancel: tokio_util::sync::CancellationToken,
    /// Each binding's unknown outcomes: the one place admission asks whether an earlier send's outcome is unknown.
    uncertainty: UncertaintyCells,
    /// Wakes schedulers on publication and retention when custody ends.
    completions: tokio::sync::watch::Sender<u64>,
    queued_operations: ProviderQueueOperationRegistry,
    prepare_scratch: Option<PrepareProviderScratch>,
    settings_catalogs:
        Arc<Mutex<HashMap<SessionRef, provider_session_machines::ProviderSettingsCatalog>>>,
    started_at_ms: i64,
    #[cfg(any(test, feature = "test-support"))]
    allow_unregistered_create_for_test: std::sync::atomic::AtomicBool,
    owner_hub: Arc<switchboard_session_events::ProviderSessionEventHub>,
    #[cfg(test)]
    catalog_lookup_pause: StdMutex<Option<AdmissionTestPause>>,
    #[cfg(test)]
    catalog_writes: std::sync::atomic::AtomicUsize,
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
    /// Pauses the next steer after its injection reply, before reading the joined turn's approver.
    #[cfg(test)]
    steer_reply_test_pause: StdMutex<Option<AdmissionTestPause>>,
    /// Pauses the next steer with its approver records pinned, before injection is sent.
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
    profile: Option<ProfileLaunch>,
    /// The boot worker of an endpoint whose Claude sessions run under accounts.
    claude: Option<ClaudeManagedBoot>,
    identity: ProviderBindingIdentity,
    connection: Arc<dyn HarnessConnection>,
    retirement: CancellationToken,
    session_setup: Arc<BindingSessionSetup>,
    approval_installed: std::sync::OnceLock<()>,
    observers_installed: std::sync::atomic::AtomicUsize,
    #[cfg(any(test, feature = "test-support"))]
    owner_door_slot: FixtureOwnerDoorSlot,
    owners: Arc<crate::session_owner_door::SessionOwnerDoor>,
}

impl ExternalProviderSupervisor {
    /// Tells `observer` of every live event of every session on `endpoint`.
    pub(crate) fn install_owner_snapshot_observer(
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
    fn endpoint_identity(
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
                |_| codex_router_antigravity_pool::PoolError::EndpointRetired.to_string(),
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
}

enum PreparedOperation {
    Existing(ConversationOperationSnapshot),
    Admitted {
        snapshot: ConversationOperationSnapshot,
        live: Arc<LiveOperation>,
    },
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

impl SupervisorInner {
    pub(super) fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }

    pub(super) fn revoke_session_mcp_token(&self, session: &SessionRef) {
        if let Some(tokens) = &self.mcp_tokens {
            tokens.revoke_session(session);
        }
    }

    pub(super) fn wake_operation_eligibility(&self, live: &LiveOperation) {
        if let Some(binding) = live.binding() {
            self.uncertainty.slot(binding).eligibility_changed();
        }
    }

    pub(super) fn finish_late_write(&self, live: &LiveOperation, reason: CustodyEnd) {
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

    pub(super) async fn record_settings_catalog(
        &self,
        target: SessionRef,
        catalog: provider_session_machines::ProviderSettingsCatalog,
    ) {
        self.settings_catalogs.lock().await.insert(target, catalog);
        #[cfg(test)]
        self.catalog_writes
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Registers the settlement for retention before making it visible to waiters.
    pub(super) async fn publish_result(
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
#[path = "external_provider_supervisor/mcp_token_lifecycle_test.rs"]
mod mcp_token_lifecycle_tests;

#[cfg(test)]
#[path = "external_provider_supervisor/provider_operation_settlement_test.rs"]
mod checked_settlement_tests;
