use super::{
    Arc, ConversationOperationFailure, EndpointRef, ExternalProviderSupervisor, OperationId,
    PreparedOperation, ProviderBindingIdentity, ProviderOperationKind, RuntimeBinding, SessionRef,
    SupervisorInner,
};
impl ExternalProviderSupervisor {
    pub fn test_state(&self) -> &Arc<SupervisorInner> {
        &self.inner
    }
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the typed operation failure at the controller boundary"
    )]
    pub fn runtime_binding_for_test(
        &self,
        endpoint: &EndpointRef,
        operation_id: &OperationId,
        target: Option<SessionRef>,
    ) -> Result<(ProviderBindingIdentity, Arc<RuntimeBinding>), ConversationOperationFailure> {
        self.runtime_binding(endpoint, operation_id, target)
    }
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the typed operation failure at the controller boundary"
    )]
    pub async fn prepare_operation_for_test(
        &self,
        deadline: router_clock::ClockInstant,
        operation_id: OperationId,
        operation_kind: ProviderOperationKind,
        binding: ProviderBindingIdentity,
        known_target: Option<&SessionRef>,
    ) -> Result<PreparedOperation, ConversationOperationFailure> {
        self.prepare_operation(
            deadline,
            operation_id,
            operation_kind,
            binding,
            known_target,
        )
        .await
    }
    pub async fn wait_for_reservation_for_test(&self, operation_id: &OperationId) {
        self.wait_for_reservation(operation_id).await
    }
}

use super::provider_admission_policy::AdmissionMode;
use router_clock::ClockInstant;

impl ExternalProviderSupervisor {
    pub fn admission_deadline_for_test(&self) -> ClockInstant {
        self.admission_deadline()
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::result_large_err,
        reason = "Admission carries the selected profile's reservation into live custody"
    )]
    pub async fn admit_scoped_for_test(
        &self,
        deadline: ClockInstant,
        operation_id: OperationId,
        operation_kind: ProviderOperationKind,
        binding: ProviderBindingIdentity,
        known_target: Option<&SessionRef>,
        mode: AdmissionMode,
        reservation: Option<Arc<dyn crate::session_authority::ReservationHandle>>,
    ) -> Result<PreparedOperation, ConversationOperationFailure> {
        self.admit_scoped(
            deadline,
            operation_id,
            operation_kind,
            binding,
            known_target,
            mode,
            reservation,
        )
        .await
    }
}
