//! Connection-level queries and shutdown for one ACP provider.
#[cfg(feature = "test-observation")]
use std::future::Future;

use super::{
    AcpRequestPayloads, AgentSessionClient, CancellationToken, ExternalProviderAdmission,
    ExternalProviderRuntimeError, Ordering, PathBuf, ProviderCapabilityReport, ProviderCommand,
};
#[cfg(any(test, feature = "test-observation"))]
use super::{
    ExternalProviderApprovalRefusalWarning, ExternalProviderPermissionObservation,
    ExternalProviderPermissionOutcome, ExternalProviderToolCall,
};
impl<P: AcpRequestPayloads> AgentSessionClient<P> {
    fn retired_operation_error(&self) -> ExternalProviderRuntimeError {
        if self.sink_closed.is_cancelled() {
            ExternalProviderRuntimeError::SinkClosed
        } else {
            ExternalProviderRuntimeError::TransportFailure
        }
    }

    #[must_use]
    pub fn admission(&self) -> &ExternalProviderAdmission {
        &self.admission
    }

    pub async fn connection_capability_report(&self) -> ProviderCapabilityReport {
        self.base_capabilities
            .clone()
            .with_auth_status(self.auth_status.read().await.clone())
    }

    pub fn take_permission_refusal(
        &self,
        operation: &P::OperationId,
    ) -> Option<super::ExternalProviderApprovalRefusalReason> {
        self.permission_refusal_reasons
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(operation)
    }

    pub fn frame_limit_exceeded(&self) -> bool {
        self.frame_observation.limit_was_exceeded()
    }

    #[must_use]
    #[cfg(any(test, feature = "test-observation"))]
    pub fn permission_observation(&self) -> ExternalProviderPermissionObservation {
        let request_count = self.permission_request_count.load(Ordering::Relaxed);
        ExternalProviderPermissionObservation {
            method: "session/request_permission",
            request_count,
            last_outcome: match self.permission_outcome.load(Ordering::Relaxed) {
                1 => Some(ExternalProviderPermissionOutcome::Cancelled),
                2 => Some(ExternalProviderPermissionOutcome::Selected),
                _ => None,
            },
            execute_tool_call_count: 0,
        }
    }

    #[cfg(any(test, feature = "test-observation"))]
    pub fn take_test_tool_calls(&self) -> Vec<ExternalProviderToolCall> {
        std::mem::take(
            &mut *self
                .test_tool_calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    #[must_use]
    pub fn retirement(&self) -> CancellationToken {
        self.retirement.clone()
    }

    pub async fn set_endpoint_id(&self, endpoint_id: String) {
        *self.endpoint_id.write().await = Some(endpoint_id);
    }

    #[cfg(any(test, feature = "test-observation"))]
    pub fn approval_refusal_warnings(&self) -> Vec<ExternalProviderApprovalRefusalWarning> {
        self.approval_refusal_warnings
            .lock()
            .map(|warnings| warnings.clone())
            .unwrap_or_default()
    }

    #[cfg(any(test, feature = "test-observation"))]
    pub fn active_approval_operation(&self, provider_session_id: &str) -> Option<P::OperationId> {
        let operation = self
            .approval_bindings
            .active
            .lock()
            .ok()
            .and_then(|contexts| {
                contexts
                    .get(provider_session_id)
                    .map(|context| context.operation_id.clone())
            })?;
        Some(operation.as_ref().clone())
    }

    #[cfg(any(test, feature = "test-observation"))]
    pub fn active_approval_count(&self) -> usize {
        self.approval_bindings
            .active
            .lock()
            .map_or(0, |contexts| contexts.len())
    }

    #[cfg(any(test, feature = "test-observation"))]
    pub async fn abort_owner_for_test(&self) {
        if let Some(task) = self.task.lock().await.as_ref() {
            task.abort();
        }
    }

    pub async fn list_sessions(
        &self,
        cwd: Option<PathBuf>,
    ) -> Result<Vec<super::ProviderSessionSummary>, ExternalProviderRuntimeError> {
        if !self.base_capabilities.supports_list {
            return Err(ExternalProviderRuntimeError::UnsupportedCapability {
                capability: "session/list",
            });
        }
        let (reply, result) = tokio::sync::oneshot::channel();
        self.commands
            .send(ProviderCommand::List { cwd, reply })
            .await
            .map_err(|_| self.retired_operation_error())?;
        result.await.map_err(|_| self.retired_operation_error())?
    }

    pub async fn shutdown(&self) {
        self.retirement.cancel();
        self.shutdown.cancel();
        if let Some(task) = self.task.lock().await.take()
            && task.await.is_err()
        {
            self.shutdown_failed.store(true, Ordering::Relaxed);
        }
    }

    #[must_use]
    pub fn shutdown_failed(&self) -> bool {
        self.shutdown_failed.load(Ordering::Relaxed)
    }

    #[cfg(feature = "test-observation")]
    pub fn observe_approval_scope_drain_for_test(
        &self,
        session: &str,
    ) -> Option<(
        Vec<provider_session_machines::session_owner::PendingTurnResponse>,
        impl Future<Output = ()> + use<P>,
    )> {
        self.approval_bindings.observe_scope_drain(session)
    }

    #[cfg(feature = "test-observation")]
    pub fn approval_scope_lock_probe_for_test(
        &self,
        session: &str,
    ) -> Option<impl Fn() -> bool + Send + Sync + use<P>> {
        self.approval_bindings.scope_lock_probe(session)
    }

    #[cfg(feature = "test-observation")]
    pub fn managed_permission_enqueued_for_test(
        &self,
    ) -> Option<agent_client_protocol::schema::v1::RequestId> {
        self.frame_observation.managed_permission_enqueued()
    }

    #[cfg(feature = "test-observation")]
    pub fn hold_permission_reply_for_test(
        &self,
        id: agent_client_protocol::schema::v1::RequestId,
    ) -> crate::provider_frame_observation::PermissionReplyProbe {
        self.frame_observation.hold_permission_reply(id)
    }

    #[cfg(feature = "test-observation")]
    pub fn retire_approval_run_for_test(
        &self,
        session: &str,
        run: switchboard_harness_contracts::TransportRun,
    ) {
        let change = switchboard_harness_contracts::TurnMembership::Retire(run.generation);
        self.approval_bindings
            .apply_membership(session, run.incarnation, change);
        self.owner_wire.apply_membership(run.incarnation, change);
    }
}
