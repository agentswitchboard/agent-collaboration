//! Re-exports the full-access mode guard from `collaboration-contracts` so Host
//! composition stays thin and never duplicates domain policy (R004), and uses
//! the Mac owner's `session_full_access` approval (D119, P1) at Central before
//! a full-access create launches or a running session moves into full access.

pub(super) use collaboration_contracts::{FULL_ACCESS_REFUSAL, is_full_access_mode};
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ProviderOperationEffect, ProviderSettingsFailure,
    ProviderSettingsFailureKind, SessionRef,
};
use switchboard_session_registration::FullAccessRequest;
use switchboard_session_store_contracts::ProviderRegistrationState;
use workspace_ids::SessionApprovalId;

use super::HostServices;
use futures_util::future::BoxFuture;
impl super::core::controller_ports::FullAccessGuardPort for HostServices {
    fn registration_required(&self) -> bool {
        self.central_start_admission.get().is_some()
    }
    fn check_session_control_target<'a>(
        &'a self,
        operation: &'a collaboration_protocol::OperationId,
        target: &'a SessionRef,
    ) -> BoxFuture<'a, Result<(), ConversationOperationFailure>> {
        Box::pin(async move {
            let registrar = self.central_start_admission.get().ok_or_else(|| {
                super::unavailable_failure(operation.clone(), Some(target.clone()))
            })?;
            registrar
                .check_session_control_target(operation, target)
                .await
        })
    }
    fn use_elevation_approval<'a>(
        &'a self,
        target: &'a SessionRef,
        id: &'a SessionApprovalId,
        mode: &'a str,
    ) -> BoxFuture<'a, Result<(), ProviderSettingsFailure>> {
        Box::pin(use_elevation_approval(self, target, id, mode))
    }
    fn use_create_approval<'a>(
        &'a self,
        request: &'a ConversationCreateRequest,
        workspace: Option<&'a workspace_ids::WorkspaceId>,
        mode: &'a str,
    ) -> BoxFuture<'a, Result<(), ConversationOperationFailure>> {
        Box::pin(use_create_approval(self, request, workspace, mode))
    }
}

/// Why full access waits for Central: this Host has no Central registration.
const NO_CENTRAL_FULL_ACCESS: &str =
    "full access needs the Mac owner's approval at Central, and this Host has no Central link";

/// Why an approval cannot be used for a start Central does not register: its
/// execution workspace is not established, so nothing can bind it.
const NO_REGISTERED_WORKSPACE: &str =
    "full access by approval needs a start registered with Central in a workspace";

/// A full-access create runs only after Central uses its approval once for
/// exactly this endpoint, operation and mode, executing in the workspace the
/// start registers in; without one it is refused.
#[expect(
    clippy::result_large_err,
    reason = "The typed failure retains the full published operation payload."
)]
pub(super) async fn use_create_approval(
    backend: &HostServices,
    request: &ConversationCreateRequest,
    registration: Option<&workspace_ids::WorkspaceId>,
    mode: &str,
) -> Result<(), ConversationOperationFailure> {
    let refuse = |message: &str| {
        super::failure(
            ConversationOperationFailureKind::AuthenticationRequired,
            ConversationOperationFailureStage::Validation,
            ProviderOperationEffect::None,
            message,
            request.operation_id.clone(),
            None,
        )
    };
    let Some(approval_id) = &request.full_access_approval_id else {
        return Err(refuse(FULL_ACCESS_REFUSAL));
    };
    let Some(registrar) = backend.central_start_admission.get() else {
        return Err(refuse(NO_CENTRAL_FULL_ACCESS));
    };
    let Some(registration) = registration else {
        return Err(refuse(NO_REGISTERED_WORKSPACE));
    };
    let endpoint_id = String::from(request.endpoint.endpoint_id.clone());
    registrar
        .consume_full_access(
            approval_id,
            registration,
            FullAccessRequest::Create {
                endpoint_id: &endpoint_id,
                operation_id: request.operation_id.as_str(),
                mode,
            },
        )
        .await
        .map_err(|refusal| refuse(&refusal.to_string()))
}

/// A running registered session moves into full access only after Central
/// uses its approval once for exactly this session and mode.
#[expect(
    clippy::result_large_err,
    reason = "The typed failure retains the full published operation payload."
)]
pub(super) async fn use_elevation_approval(
    supervisor: &HostServices,
    target: &SessionRef,
    approval_id: &SessionApprovalId,
    mode: &str,
) -> Result<(), ProviderSettingsFailure> {
    let refuse = |message: &str| {
        super::provider_settings_control::failure(
            ProviderSettingsFailureKind::WrongActor,
            target,
            message,
        )
    };
    let Some(registrar) = supervisor.central_start_admission.get() else {
        return Err(refuse(NO_CENTRAL_FULL_ACCESS));
    };
    let registered = supervisor
        .store
        .lock()
        .await
        .provider_registration_state(target)
        .await
        .map_err(|_| refuse("the session's Central registration could not be read"))?;
    let Some(ProviderRegistrationState::Registered {
        binding,
        attachment,
    }) = registered
    else {
        return Err(refuse(
            "full access by approval needs a session registered with Central",
        ));
    };
    let agent_session_id =
        workspace_ids::SessionId::try_from(String::from(target.session_id.clone()))
            .map_err(|_| refuse("the session id is not valid for Central"))?;
    registrar
        .consume_full_access(
            approval_id,
            // The session runs in the workspace it registered in.
            &attachment.workspace_id,
            FullAccessRequest::Elevate {
                central_session_id: &binding.central_session_id,
                agent_session_id: &agent_session_id,
                mode,
            },
        )
        .await
        .map_err(|refusal| refuse(&refusal.to_string()))
}

#[cfg(test)]
#[path = "provider_full_access_guard_test.rs"]
mod tests;
