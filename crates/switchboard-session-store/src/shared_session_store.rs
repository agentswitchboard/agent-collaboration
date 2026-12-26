//! Both access paths serialize on the same mutex as maintenance and registration.
use crate::ProviderOperationStore;
use collaboration_protocol::{
    EndpointRef, OperationId, ProviderBindingIdentity, ProviderOperationEffect,
    ProviderPromptStopReason, ProviderReconciliationState, SessionRef,
};
use std::{future::Future, pin::Pin, sync::Arc};
use switchboard_session_store_contracts::{
    ProviderOperationAdmission, ProviderOperationAdmissionResult, ProviderOperationRecord,
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderRegistrationRead,
    ProviderRegistrationState, ProviderSessionBinding, ProviderSessionEnding,
    ProviderSessionRecord, ReadableProviderRegistration, SessionDesiredState, SessionStore,
    SessionStoreGuard, SessionStoreReadPort, StoreFuture, StoredUncertainOperation,
    StoredUncertainOperationsScan,
};
use tokio::sync::{Mutex, OwnedMutexGuard};
use workspace_ids::{CentralSessionId, SessionId};

#[derive(Clone)]
pub struct SharedSessionStore(Arc<Mutex<ProviderOperationStore>>);

impl SharedSessionStore {
    pub fn new(store: Arc<Mutex<ProviderOperationStore>>) -> Self {
        Self(store)
    }
}

struct LockedProviderOperationStore(OwnedMutexGuard<ProviderOperationStore>);

impl SessionStore for SharedSessionStore {
    fn lock(&self) -> Pin<Box<dyn Future<Output = Box<dyn SessionStoreGuard + Send>> + Send + '_>> {
        Box::pin(async move {
            let guard = Arc::clone(&self.0).lock_owned().await;
            Box::new(LockedProviderOperationStore(guard)) as Box<dyn SessionStoreGuard + Send>
        })
    }
}

impl SessionStoreReadPort for SharedSessionStore {
    fn archived_session<'a>(
        &'a self,
        id: &'a SessionId,
    ) -> StoreFuture<'a, Option<switchboard_session_store_contracts::ArchivedSession>> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .archived_session(id)
                .await
                .map_err(Into::into)
        })
    }

    fn session_desired_state_by_id<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<SessionDesiredState>> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .session_desired_state_by_id(session_id)
                .await
                .map_err(Into::into)
        })
    }

    fn session_record<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderSessionRecord>> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .session_record(target)
                .await
                .map_err(Into::into)
        })
    }

    fn list_sessions<'call>(
        &'call self,
        endpoint: &'call EndpointRef,
    ) -> StoreFuture<'call, Vec<ProviderSessionRecord>> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .list_sessions(endpoint)
                .await
                .map_err(Into::into)
        })
    }

    fn managed_session_read_denied<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, bool> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .managed_session_read_denied(target)
                .await
                .map_err(Into::into)
        })
    }

    fn provider_registration_state<'call>(
        &'call self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderRegistrationState>> {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .provider_registration_state(target)
                .await
                .map_err(Into::into)
        })
    }

    fn lookup_registered_scope<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<(SessionRef, ProviderRegistrationAttachment, CentralSessionId)>>
    {
        Box::pin(async move {
            self.0
                .lock()
                .await
                .lookup_registered_scope(session_id)
                .await
                .map_err(Into::into)
        })
    }
}

impl SessionStoreGuard for LockedProviderOperationStore {
    fn archived_session<'a>(
        &'a mut self,
        id: &'a SessionId,
    ) -> StoreFuture<'a, Option<switchboard_session_store_contracts::ArchivedSession>> {
        Box::pin(async move { self.0.archived_session(id).await.map_err(Into::into) })
    }
    fn set_session_desired_state<'call>(
        &'call mut self,
        target: &'call SessionRef,
        desired_state: SessionDesiredState,
        updated_at_ms: i64,
    ) -> StoreFuture<'call, bool> {
        Box::pin(async move {
            self.0
                .set_session_desired_state(target, desired_state, updated_at_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn session_state_for_target<'call>(
        &'call mut self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<(SessionDesiredState, u64)>> {
        Box::pin(async move {
            self.0
                .session_state_for_target(target)
                .await
                .map_err(Into::into)
        })
    }

    fn session_desired_state_by_id<'call>(
        &'call mut self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<SessionDesiredState>> {
        Box::pin(async move {
            self.0
                .session_desired_state_by_id(session_id)
                .await
                .map_err(Into::into)
        })
    }

    fn closed_provider_sessions<'call>(
        &'call mut self,
        enrollment_id: &'call str,
    ) -> StoreFuture<'call, Vec<ReadableProviderRegistration>> {
        Box::pin(async move {
            self.0
                .closed_provider_sessions(enrollment_id)
                .await
                .map_err(Into::into)
        })
    }

    fn admit<'call>(
        &'call mut self,
        admission: ProviderOperationAdmission,
    ) -> StoreFuture<'call, ProviderOperationAdmissionResult> {
        Box::pin(async move { self.0.admit(admission).await.map_err(Into::into) })
    }

    fn admit_queued_prompt_at_dispatch<'call>(
        &'call mut self,
        admission: ProviderOperationAdmission,
        target: &'call SessionRef,
        dispatched_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord> {
        Box::pin(async move {
            self.0
                .admit_queued_prompt_at_dispatch(admission, target, dispatched_at_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn admit_with_target<'call>(
        &'call mut self,
        admission: ProviderOperationAdmission,
        target: Option<&'call SessionRef>,
        dispatched_at_ms: Option<i64>,
        antigravity_account_id: Option<uuid::Uuid>,
        may_commit: Box<dyn FnOnce() -> bool + Send + 'call>,
    ) -> StoreFuture<'call, Option<ProviderOperationAdmissionResult>> {
        Box::pin(async move {
            self.0
                .admit_with_target(
                    admission,
                    target,
                    dispatched_at_ms,
                    antigravity_account_id,
                    may_commit,
                )
                .await
                .map_err(Into::into)
        })
    }

    fn inspect<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
    ) -> StoreFuture<'call, Option<ProviderOperationRecord>> {
        Box::pin(async move { self.0.inspect(operation_id).await.map_err(Into::into) })
    }

    fn unknown_operations<'call>(
        &'call mut self,
        binding: &'call ProviderBindingIdentity,
    ) -> StoreFuture<'call, Vec<(OperationId, Option<SessionRef>)>> {
        Box::pin(async move { self.0.unknown_operations(binding).await.map_err(Into::into) })
    }

    fn blocking_uncertain_operation_ids<'call>(
        &'call mut self,
        binding: &'call ProviderBindingIdentity,
        target: Option<&'call SessionRef>,
    ) -> StoreFuture<'call, Vec<OperationId>> {
        Box::pin(async move {
            self.0
                .blocking_uncertain_operation_ids(binding, target)
                .await
                .map_err(Into::into)
        })
    }

    fn stored_uncertain_operations<'call>(
        &'call mut self,
        binding: &'call ProviderBindingIdentity,
    ) -> StoreFuture<'call, Vec<StoredUncertainOperation>> {
        Box::pin(async move {
            self.0
                .stored_uncertain_operations(binding)
                .await
                .map_err(Into::into)
        })
    }

    fn stored_uncertain_operations_scan<'call>(
        &'call mut self,
        binding: &'call ProviderBindingIdentity,
    ) -> StoreFuture<'call, StoredUncertainOperationsScan> {
        Box::pin(async move {
            self.0
                .stored_uncertain_operations_scan(binding)
                .await
                .map_err(Into::into)
        })
    }

    fn mark_may_have_dispatched<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        dispatched_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord> {
        Box::pin(async move {
            self.0
                .mark_may_have_dispatched(operation_id, dispatched_at_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn mark_may_have_dispatched_if<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        dispatched_at_ms: i64,
        may_commit: Box<dyn FnOnce() -> bool + Send + 'call>,
    ) -> StoreFuture<'call, Option<ProviderOperationRecord>> {
        Box::pin(async move {
            self.0
                .mark_may_have_dispatched_if(operation_id, dispatched_at_ms, may_commit)
                .await
                .map_err(Into::into)
        })
    }

    fn unmark_undispatched<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        updated_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord> {
        Box::pin(async move {
            self.0
                .unmark_undispatched(operation_id, updated_at_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn record_target<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        target: &'call SessionRef,
        observed_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord> {
        Box::pin(async move {
            self.0
                .record_target(operation_id, target, observed_at_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn record_terminal<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        effect: ProviderOperationEffect,
        reconciliation_state: ProviderReconciliationState,
        terminal_stop_reason: Option<ProviderPromptStopReason>,
        terminal_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord> {
        Box::pin(async move {
            self.0
                .record_terminal(
                    operation_id,
                    effect,
                    reconciliation_state,
                    terminal_stop_reason,
                    terminal_at_ms,
                )
                .await
                .map_err(Into::into)
        })
    }

    fn reconcile_unowned_operation<'call>(
        &'call mut self,
        record: ProviderOperationRecord,
        observed_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord> {
        Box::pin(async move {
            self.0
                .reconcile_unowned_operation(record, observed_at_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn record_not_reconcilable<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        observed_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord> {
        Box::pin(async move {
            self.0
                .record_not_reconcilable(operation_id, observed_at_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn confirm_recorded_target<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        observed_at_ms: i64,
    ) -> StoreFuture<'call, ProviderOperationRecord> {
        Box::pin(async move {
            self.0
                .confirm_recorded_target(operation_id, observed_at_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn settle_session_operation<'call>(
        &'call mut self,
        operation_id: &'call OperationId,
        record: &'call ProviderSessionRecord,
    ) -> StoreFuture<'call, ()> {
        Box::pin(async move {
            self.0
                .settle_session_operation(operation_id, record)
                .await
                .map_err(Into::into)
        })
    }

    fn record_session<'call>(
        &'call mut self,
        record: &'call ProviderSessionRecord,
    ) -> StoreFuture<'call, ()> {
        Box::pin(async move { self.0.record_session(record).await.map_err(Into::into) })
    }

    fn record_session_mode<'call>(
        &'call mut self,
        target: &'call SessionRef,
        requested_mode: &'call str,
        updated_at_ms: i64,
    ) -> StoreFuture<'call, ()> {
        Box::pin(async move {
            self.0
                .record_session_mode(target, requested_mode, updated_at_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn session_record<'call>(
        &'call mut self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderSessionRecord>> {
        Box::pin(async move { self.0.session_record(target).await.map_err(Into::into) })
    }

    fn list_sessions<'call>(
        &'call mut self,
        endpoint: &'call EndpointRef,
    ) -> StoreFuture<'call, Vec<ProviderSessionRecord>> {
        Box::pin(async move { self.0.list_sessions(endpoint).await.map_err(Into::into) })
    }

    fn lookup_provider_registration<'call>(
        &'call mut self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<ProviderRegistrationRead>> {
        Box::pin(async move {
            self.0
                .lookup_provider_registration(session_id)
                .await
                .map_err(Into::into)
        })
    }

    fn lookup_registered_attachment<'call>(
        &'call mut self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<(SessionRef, ProviderRegistrationAttachment)>> {
        Box::pin(async move {
            self.0
                .lookup_registered_attachment(session_id)
                .await
                .map_err(Into::into)
        })
    }

    fn lookup_registered_scope<'call>(
        &'call mut self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<(SessionRef, ProviderRegistrationAttachment, CentralSessionId)>>
    {
        Box::pin(async move {
            self.0
                .lookup_registered_scope(session_id)
                .await
                .map_err(Into::into)
        })
    }

    fn session_target<'call>(
        &'call mut self,
        session_id: &'call SessionId,
    ) -> StoreFuture<'call, Option<SessionRef>> {
        Box::pin(async move { self.0.session_target(session_id).await.map_err(Into::into) })
    }

    fn list_registered_attachments<'call>(
        &'call mut self,
    ) -> StoreFuture<'call, Vec<(SessionRef, ProviderRegistrationAttachment)>> {
        Box::pin(async move {
            self.0
                .list_registered_attachments()
                .await
                .map_err(Into::into)
        })
    }

    fn list_registered_scopes<'call>(
        &'call mut self,
    ) -> StoreFuture<'call, Vec<ReadableProviderRegistration>> {
        Box::pin(async move { self.0.list_registered_scopes().await.map_err(Into::into) })
    }

    fn unsettled_provider_registrations<'call>(
        &'call mut self,
    ) -> StoreFuture<'call, Vec<(SessionRef, ProviderRegistrationState)>> {
        Box::pin(async move {
            self.0
                .unsettled_provider_registrations()
                .await
                .map_err(Into::into)
        })
    }

    fn record_provider_launch<'call>(
        &'call mut self,
        record: &'call ProviderSessionRecord,
        attachment: &'call ProviderRegistrationAttachment,
        launch: &'call ProviderRegistrationLaunch,
    ) -> StoreFuture<'call, ()> {
        Box::pin(async move {
            self.0
                .record_provider_launch(record, attachment, launch)
                .await
                .map_err(Into::into)
        })
    }

    fn provider_registration_state<'call>(
        &'call mut self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderRegistrationState>> {
        Box::pin(async move {
            self.0
                .provider_registration_state(target)
                .await
                .map_err(Into::into)
        })
    }

    fn managed_session_read_denied<'call>(
        &'call mut self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, bool> {
        Box::pin(async move {
            self.0
                .managed_session_read_denied(target)
                .await
                .map_err(Into::into)
        })
    }

    fn reopen_registration_state<'call>(
        &'call mut self,
        target: &'call SessionRef,
    ) -> StoreFuture<'call, Option<ProviderRegistrationState>> {
        Box::pin(async move {
            self.0
                .reopen_registration_state(target)
                .await
                .map_err(Into::into)
        })
    }

    fn save_provider_registration<'call>(
        &'call mut self,
        target: &'call SessionRef,
        attachment: &'call ProviderRegistrationAttachment,
        binding: &'call ProviderSessionBinding,
        now_ms: i64,
    ) -> StoreFuture<'call, ()> {
        Box::pin(async move {
            self.0
                .save_provider_registration(target, attachment, binding, now_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn settle_provider_registration<'call>(
        &'call mut self,
        target: &'call SessionRef,
        attachment: &'call ProviderRegistrationAttachment,
        ending: &'call ProviderSessionEnding,
        now_ms: i64,
    ) -> StoreFuture<'call, bool> {
        Box::pin(async move {
            self.0
                .settle_provider_registration(target, attachment, ending, now_ms)
                .await
                .map_err(Into::into)
        })
    }
}

#[cfg(test)]
#[path = "shared_session_store_test.rs"]
mod tests;
