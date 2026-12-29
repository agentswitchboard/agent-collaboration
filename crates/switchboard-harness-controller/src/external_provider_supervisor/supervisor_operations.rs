use super::{LiveOperation, SupervisorInner, provider_operation_finish};
use crate::provider_operation_custody::CustodyEnd;
use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationSettlement, OperationId, SessionRef,
};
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
