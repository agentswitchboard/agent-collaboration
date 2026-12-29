//! Host composition and provider-specific adapters for the neutral controller.
mod account_doors;
mod managed_create_settlement;
mod managed_doors;
pub(crate) use core::ManagedDoorSaves;
pub(crate) use managed_doors::{
    ManagedEndpointBoot, ManagedWorkerStarter, WorkerStartFuture,
    older_antigravity_sessions::OlderAccountOpener, older_session_worker::OlderStart,
    older_sessions::OlderSessionsBoot,
};
pub(crate) mod harness_connection;
pub use core::{
    ConnectionShutdown, HarnessConnection, PromptBusyPolicy, PromptRefusal, PromptSelectionRefusal,
    ProviderPromptContentsRequest,
};
pub(crate) use core::{
    ExactTurnSteer, OwnerPromptPlacement, PrepareProviderScratch, RuntimeBinding, SessionQueuePlan,
    failure, operation_store_deadline_failed, restore_failure_text, unavailable_failure,
};
#[cfg(any(test, feature = "test-support"))]
pub use core::{
    FixtureOwnerDoorSlot, HarnessConnectionTestSupport, HeldResult, LiveOperation,
    OperationFailureCause, provider_admission_policy, provider_create_failure,
    provider_operation_finish,
};
pub use harness_connection::ExternalProviderBinding;
pub(crate) use harness_connection::{AccountDoorStarter, ProfileLaunch, StartedAccountDoor};
use switchboard_harness_controller::external_provider_supervisor as core;
#[cfg(test)]
pub(crate) mod coded_restore_failure_cases;
#[cfg(test)]
pub(crate) use core::{
    AdmissionTestPause, MAX_RETAINED_SETTLEMENTS, OPERATION_DRAIN_BUDGET, PreparedOperation,
    provider_create_result, provider_owner_delivery, provider_owner_operations,
    provider_prompt_contents, runtime_failure, snapshot_settings, supervisor_test_pauses,
};
#[cfg(test)]
pub(crate) use provider_operation_failure::assert_failure;
mod provider_notice_delivery;
#[cfg(test)]
mod provider_operation_failure;
#[cfg(test)]
pub(crate) mod retention_fixture;
#[cfg(test)]
mod retention_signals_test;
pub use provider_notice_delivery::ManagedAcpNoticeAdapter;
#[cfg(any(test, feature = "test-support"))]
pub use provider_notice_delivery::provider_approval_notice_delivery::NoticeDeliveryPauses;
pub(crate) use provider_notice_delivery::provider_approval_notice_delivery::{
    ApprovalNoticeWakePort, AwakeTierOfferOutcome, ManagedApprovalNoticePort, NoticeCredentials,
    TerminalPreLoadCheck, WakeSavedStateCheck, WakeSessionLoad, WakeStartMode,
    single_notice_prompt,
};

mod central_registration_composition;
mod provider_conversation_backend;
pub(crate) use provider_conversation_backend::SessionControlRequest;
mod provider_conversation_create;
mod provider_full_access_guard;
#[cfg(test)]
mod provider_owner_prompt;
mod provider_remote_create;
#[cfg(test)]
mod provider_session_scratch;
mod provider_session_title_forwarding;
mod provider_settings_control;
mod supervisor_builder;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod supervisor_named_points;
#[cfg(test)]
use crate::provider_operation_custody::CustodyEnd;
use crate::provider_operation_settlement::ProviderOperationCompletion;
#[cfg(test)]
use crate::provider_operation_settlement::provider_session_record;
#[cfg(test)]
use collaboration_contracts::ProviderConversationBackend;
use collaboration_contracts::ProviderConversationFuture;
#[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
use collaboration_protocol::EndpointRef;
#[cfg(test)]
use collaboration_protocol::{
    ConversationBindingIdentity, ConversationCancelRequest, ConversationOperationReconcileRequest,
    ConversationOperationSettlement, ConversationOperationShowRequest,
    ConversationOperationSnapshot, ConversationOperationSubmission,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, ConversationPromptRequest,
    NonEmptyText, ProviderBindingIdentity, ProviderOperationKind, ProviderOperationStage,
    ProviderReconciliationState,
};
use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, OperationId, ProviderOperationEffect, SessionRef,
};
#[cfg(test)]
pub(crate) use provider_settings_control::{failure as settings_failure, setting_outcome_unknown};
#[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
use std::collections::HashMap;
use std::sync::Arc;

#[cfg(test)]
use switchboard_session_store_contracts::ProviderOperationAdmission;
use switchboard_session_store_contracts::SessionStore;
#[cfg(test)]
use tokio::sync::Mutex;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub type ExternalProviderSupervisor = HostSupervisor;

#[derive(Clone)]
pub struct HostSupervisor {
    controller: core::ExternalProviderSupervisor,
    intake: core::controller_ports::StartIntake,
    services: Arc<HostServices>,
    #[cfg(any(test, feature = "test-support"))]
    allow_unregistered_create_for_test: Arc<std::sync::atomic::AtomicBool>,
}
impl std::ops::Deref for HostSupervisor {
    type Target = core::ExternalProviderSupervisor;
    fn deref(&self) -> &Self::Target {
        &self.controller
    }
}
type ReleaseCodex = Arc<dyn Fn(&collaboration_protocol::SessionRef) + Send + Sync>;

struct HostServices {
    release_codex: std::sync::OnceLock<ReleaseCodex>,
    central_start_admission:
        Arc<std::sync::OnceLock<switchboard_session_registration::ProviderSessionRegistration>>,
    title_producer: std::sync::OnceLock<switchboard_session_registration::SessionTitleProducer>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    store: Arc<dyn SessionStore>,
    owner_hub: Arc<switchboard_session_events::ProviderSessionEventHub>,
    operation_tasks: TaskTracker,
    central_registration_stop: CancellationToken,
    approvals: harness_connection::ApprovalInstaller,
    #[cfg(test)]
    fixture_store: Arc<Mutex<switchboard_session_store::ProviderOperationStore>>,
    #[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
    pools: HashMap<EndpointRef, Arc<std::sync::OnceLock<Arc<account_doors::ManagedDoors>>>>,
}
impl HostSupervisor {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn enable_unregistered_create_for_test(&self) {
        self.allow_unregistered_create_for_test
            .store(true, std::sync::atomic::Ordering::Release)
    }
    #[cfg(any(test, feature = "test-support", feature = "runtime-test-support"))]
    fn pool_for_test(&self, endpoint: &EndpointRef) -> Option<&account_doors::ManagedDoors> {
        Some(self.services.pools.get(endpoint)?.get()?.as_ref())
    }
    #[cfg(any(test, feature = "runtime-test-support"))]
    pub fn antigravity_pool_for_test(
        &self,
        endpoint: &EndpointRef,
    ) -> Option<Arc<codex_router_antigravity_pool::AntigravityAccountPool>> {
        self.pool_for_test(endpoint)?.pool().cloned()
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
