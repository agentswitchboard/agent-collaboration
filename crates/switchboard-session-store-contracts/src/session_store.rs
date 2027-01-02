use crate::{
    ProviderOperationAdmission, ProviderOperationAdmissionResult, ProviderOperationRecord,
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderRegistrationRead,
    ProviderRegistrationState, ProviderSessionBinding, ProviderSessionEnding,
    ProviderSessionRecord, ReadableProviderRegistration, SessionDesiredState, SessionStoreError,
    StoredUncertainOperation,
};
use collaboration_protocol::{
    EndpointRef, OperationId, ProviderBindingIdentity, ProviderOperationEffect,
    ProviderPromptStopReason, ProviderReconciliationState, SessionRef,
};
use std::{future::Future, pin::Pin};
use workspace_ids::{CentralSessionId, SessionId};

pub type StoreFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, SessionStoreError>> + Send + 'a>>;

/// A settled registration can name history but cannot load an agent.
pub struct ArchivedSession {
    pub target: SessionRef,
    pub attachment: ProviderRegistrationAttachment,
    pub generation: workspace_ids::AttachmentGeneration,
}

/// Exclusive lock-acquiring session store handle for controllers and writers.
pub trait SessionStore: Send + Sync {
    /// Wait without retaining the store lock until the session is safe to reopen.
    fn wait_for_account<'a>(&'a self, target: &'a SessionRef) -> StoreFuture<'a, ()>;
    fn lock(&self) -> Pin<Box<dyn Future<Output = Box<dyn SessionStoreGuard + Send>> + Send + '_>>;
}

/// Holds exclusive access across a sequence of operations until dropped.
pub trait SessionStoreGuard: Send {
    /// The caller supplies a fresh UUIDv7. Recording the same harness fork again
    /// preserves its original identity and place in the cleanup queue.
    fn record_ephemeral_fork<'call>(
        &'call mut self,
        endpoint: &'call EndpointRef,
        harness_session_id: &'call str,
        fork_id: &'call str,
        now_ms: i64,
    ) -> StoreFuture<'call, ()>;

    fn clear_ephemeral_fork<'call>(
        &'call mut self,
        endpoint: &'call EndpointRef,
        harness_session_id: &'call str,
    ) -> StoreFuture<'call, ()>;

    fn pending_ephemeral_forks<'call>(
        &'call mut self,
        endpoint: &'call EndpointRef,
    ) -> StoreFuture<'call, Vec<String>>;

    fn archived_session<'a>(
        &'a mut self,
        id: &'a SessionId,
    ) -> StoreFuture<'a, Option<ArchivedSession>>;
    // --- Operation admission, inspection & uncertain scans (16 methods) ---
    fn admit<'call>(
        &'call mut self,
        admission: ProviderOperationAdmission,
    ) -> StoreFuture<'call, ProviderOperationAdmissionResult>;
    fn admit_queued_prompt_at_dispatch<'call>(
        &'call mut self,
        admission: ProviderOperationAdmission,
        target: &'call SessionRef,
        dispatched_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord>;
    fn admit_with_target<'call>(
        &'call mut self,
        admission: ProviderOperationAdmission,
        target: Option<&'call SessionRef>,
        dispatched_at_ms: Option<i64>,
        antigravity_account_id: Option<uuid::Uuid>,
        may_commit: Box<dyn FnOnce() -> bool + Send + 'call>,
    ) -> StoreFuture<'call, Option<ProviderOperationAdmissionResult>>;
    fn inspect<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
    ) -> StoreFuture<'call, Option<ProviderOperationRecord>>;
    fn unknown_operations<'call>(
        &'call mut self,
        binding: &'call ProviderBindingIdentity,
    ) -> StoreFuture<'call, Vec<(OperationId, Option<SessionRef>)>>;
    fn blocking_uncertain_operation_ids<'call>(
        &'call mut self,
        binding: &'call ProviderBindingIdentity,
        target: Option<&'call SessionRef>,
    ) -> StoreFuture<'call, Vec<OperationId>>;
    fn stored_uncertain_operations<'call>(
        &'call mut self,
        binding: &'call ProviderBindingIdentity,
    ) -> StoreFuture<'call, Vec<StoredUncertainOperation>>;
    fn mark_may_have_dispatched<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        dispatched_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord>;
    fn mark_may_have_dispatched_if<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        dispatched_at_ms: i64,
        may_commit: Box<dyn FnOnce() -> bool + Send + 'call>,
    ) -> StoreFuture<'call, Option<ProviderOperationRecord>>;
    fn unmark_undispatched<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        updated_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord>;
    fn record_target<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        target: &'call SessionRef,
        observed_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord>;
    fn record_terminal<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        effect: ProviderOperationEffect,
        reconciliation_state: ProviderReconciliationState,
        terminal_stop_reason: Option<ProviderPromptStopReason>,
        terminal_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord>;
    fn reconcile_unowned_operation<'call>(
        &'call mut self,
        record: ProviderOperationRecord,
        observed_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord>;
    fn record_not_reconcilable<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        observed_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord>;
    fn confirm_recorded_target<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        observed_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord>;

    // --- Session records & settlement ---
    fn set_session_desired_state<'call>(
        &'call mut self,
        target: &'call SessionRef,
        desired_state: SessionDesiredState,
        updated_at_ms: i64,
    ) -> StoreFuture<'call, bool>;
    /// The visible exact target's state and close count for work admission.
    fn session_state_for_target<'call>(
        &'call mut self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<(SessionDesiredState, u64)>>;
    fn session_desired_state_by_id<'call>(
        &'call mut self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<SessionDesiredState>>;
    fn closed_provider_sessions<'call>(
        &'call mut self,
        enrollment_id: &'call str,
    ) -> StoreFuture<'call, Vec<ReadableProviderRegistration>>;
    fn settle_session_operation<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        record: &'call ProviderSessionRecord,
    ) -> StoreFuture<'call, ()>;
    fn record_session<'call>(
        &'call mut self,
        record: &'call ProviderSessionRecord,
    ) -> StoreFuture<'call, ()>;
    fn record_session_mode<'call>(
        &'call mut self,
        target: &'call SessionRef,
        requested_mode: &'call str,
        updated_at_ms: i64,
    ) -> StoreFuture<'call, ()>;
    /// Only confirmed values replace stored selections. A model change clears
    /// the previous model's effort unless its replacement was confirmed with it.
    fn record_session_selection<'call>(
        &'call mut self,
        target: &'call SessionRef,
        requested_model: Option<&'call str>,
        requested_effort: Option<&'call str>,
        updated_at_ms: i64,
    ) -> StoreFuture<'call, ()>;
    fn record_provider_resume_session_id<'call>(
        &'call mut self,
        target: &'call SessionRef,
        resume_session_id: &'call collaboration_protocol::SessionId,
        updated_at_ms: i64,
    ) -> StoreFuture<'call, ()>;
    fn session_record<'call>(
        &'call mut self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderSessionRecord>>;
    fn list_sessions<'call>(
        &'call mut self,
        endpoint: &'call EndpointRef,
    ) -> StoreFuture<'call, Vec<ProviderSessionRecord>>;

    // --- Managed registrations (13 methods) ---
    fn lookup_provider_registration<'call>(
        &'call mut self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<ProviderRegistrationRead>>;
    fn lookup_registered_attachment<'call>(
        &'call mut self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<(SessionRef, ProviderRegistrationAttachment)>>;
    fn lookup_registered_scope<'call>(
        &'call mut self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<(SessionRef, ProviderRegistrationAttachment, CentralSessionId)>>;
    fn session_target<'call>(
        &'call mut self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<SessionRef>>;
    fn list_registered_attachments<'call>(
        &'call mut self,
    ) -> StoreFuture<'call, Vec<(SessionRef, ProviderRegistrationAttachment)>>;
    fn list_registered_scopes<'call>(
        &'call mut self,
    ) -> StoreFuture<'call, Vec<ReadableProviderRegistration>>;
    fn unsettled_provider_registrations<'call>(
        &'call mut self,
    ) -> StoreFuture<'call, Vec<(SessionRef, ProviderRegistrationState)>>;
    fn record_provider_launch<'call>(
        &'call mut self,
        record: &'call ProviderSessionRecord,
        attachment: &'call ProviderRegistrationAttachment,
        launch: &'call ProviderRegistrationLaunch,
    ) -> StoreFuture<'call, ()>;
    fn provider_registration_state<'call>(
        &'call mut self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderRegistrationState>>;
    fn managed_session_read_denied<'call>(
        &'call mut self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, bool>;
    fn reopen_registration_state<'call>(
        &'call mut self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderRegistrationState>>;
    fn save_provider_registration<'call>(
        &'call mut self,
        target: &'call SessionRef,
        attachment: &'call ProviderRegistrationAttachment,
        binding: &'call ProviderSessionBinding,
        now_ms: i64,
    ) -> StoreFuture<'call, ()>;
    fn settle_provider_registration<'call>(
        &'call mut self,
        target: &'call SessionRef,
        attachment: &'call ProviderRegistrationAttachment,
        ending: &'call ProviderSessionEnding,
        now_ms: i64,
    ) -> StoreFuture<'call, bool>;
}

/// Each read takes the same lock as a writer for the duration of that call.
pub trait SessionStoreReadPort: Send + Sync {
    fn list_sessions_with_unreadable_count<'call>(
        &'call self,
        endpoint: &'call EndpointRef,
    ) -> StoreFuture<'call, (Vec<ProviderSessionRecord>, u32)> {
        Box::pin(async move {
            self.list_sessions(endpoint)
                .await
                .map(|records| (records, 0))
        })
    }
    fn archived_session<'a>(
        &'a self,
        _id: &'a SessionId,
    ) -> StoreFuture<'a, Option<ArchivedSession>>;
    fn session_desired_state_by_id<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<SessionDesiredState>>;
    fn session_record<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderSessionRecord>>;
    fn list_sessions<'call>(
        &'call self,
        endpoint: &'call EndpointRef,
    ) -> StoreFuture<'call, Vec<ProviderSessionRecord>>;
    fn managed_session_read_denied<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, bool>;
    fn provider_registration_state<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderRegistrationState>>;
    fn lookup_registered_scope<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<(SessionRef, ProviderRegistrationAttachment, CentralSessionId)>>;
}
