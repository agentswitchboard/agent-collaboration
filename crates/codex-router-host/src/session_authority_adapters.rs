//! Bind controller lifetimes to the Mac's existing registration and custody owners.
use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use switchboard_harness_controller::session_authority::ApprovalRunKey;
use switchboard_harness_controller::session_authority::{
    RegistrationDisposition, RegistrationFailure, ReservationHandle, SessionApprovalHookPort,
    SessionRegistrationPort,
};
use switchboard_session_events::{SessionLogWriter, session_log_input};
use switchboard_session_log::SessionRegistrationBinding;
use switchboard_session_registration as registration;
use tokio_util::sync::CancellationToken;
use workspace_ids::{CentralSessionId, WorkspaceId};

pub(crate) struct SessionLogHeaderAdapter(pub(crate) std::sync::Arc<SessionLogWriter>);

impl registration::SessionHeaderRecorder for SessionLogHeaderAdapter {
    fn ensure_registered_session<'call>(
        &'call self,
        target: &'call SessionRef,
        central_session_id: &'call CentralSessionId,
        workspace_id: &'call WorkspaceId,
    ) -> BoxFuture<'call, Result<(), String>> {
        Box::pin(async move {
            let board = collaboration_protocol::ProviderIdentity::session_to_board(target)?;
            let binding = SessionRegistrationBinding {
                central_session_id: central_session_id.clone(),
                workspace_id: Some(workspace_id.clone()),
            };
            self.0
                .ensure_registered_session(&session_log_input(&board), &binding)
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        })
    }
}

use switchboard_approval_custody::SessionOwnerApprovalBindings;
pub(crate) struct ApprovalHooks(
    pub(crate) SessionOwnerApprovalBindings<SessionRef, ApprovalRunKey>,
);
impl SessionApprovalHookPort for ApprovalHooks {
    fn bind_session_run(&self, target: &SessionRef, id: String, run: ApprovalRunKey) {
        self.0.bind_session_run(target, id, run);
    }
    fn retire_session(&self, target: &SessionRef, id: &str) {
        self.0.retire_session(target, id);
    }
    fn close_session_run(&self, target: &SessionRef, id: &str, run: &ApprovalRunKey) -> bool {
        self.0.close_session_run(target, id, run)
    }
}

pub(crate) fn project_failure(
    failure: registration::RegistrationFailure,
    stopping: bool,
) -> RegistrationFailure {
    use registration::RegistrationFailure as Failure;
    let disposition = match &failure {
        _ if stopping => RegistrationDisposition::Stopping,
        Failure::Refused(_) | Failure::AddressEnded | Failure::AlreadyRegistered => {
            RegistrationDisposition::CentralRefused
        }
        Failure::Authority
        | Failure::LinkChanged
        | Failure::WorkspaceRequired
        | Failure::Selection(_)
        | Failure::UnsupportedProgram
        | Failure::Store
        | Failure::KeyUnavailable
        | Failure::PossiblySent => RegistrationDisposition::NotKept,
    };
    RegistrationFailure {
        disposition,
        kind: failure.failure_kind(),
        diagnostic: failure.diagnostic(),
        message: failure.message(),
    }
}
pub(crate) struct LaunchRegistration(pub(crate) registration::ProviderLaunchRegistration);
impl SessionRegistrationPort for LaunchRegistration {
    fn validate_launch_link(&self) -> Result<(), RegistrationFailure> {
        self.0
            .validate_launch_link()
            .map_err(|failure| project_failure(failure, false))
    }
    fn unsupported_program(&self) -> RegistrationFailure {
        project_failure(registration::RegistrationFailure::UnsupportedProgram, false)
    }
    fn register_opening(
        self: Box<Self>,
        target: SessionRef,
        stopped: &CancellationToken,
    ) -> BoxFuture<'_, Result<(), RegistrationFailure>> {
        Box::pin(async move {
            self.0
                .register_opening(target, stopped)
                .await
                .map_err(|failure| project_failure(failure, stopped.is_cancelled()))
        })
    }
}

pub(crate) struct PoolReservation(
    pub(crate) codex_router_antigravity_pool::AccountReservationGuard,
);
impl ReservationHandle for PoolReservation {
    fn id(&self) -> uuid::Uuid {
        self.0.id()
    }
    fn record_pin(&self, session: String) -> bool {
        self.0.record_pin(session).is_ok()
    }
    fn commit_to_live_session(&self) {
        self.0.commit_to_live_session();
    }
}

#[cfg(test)]
#[path = "session_authority_adapters_test.rs"]
mod tests;

pub(crate) struct SideRegistration {
    pub(crate) registration: registration::ProviderLaunchRegistration,
    pub(crate) parent: workspace_ids::SessionReadAddress,
    pub(crate) owner: workspace_ids::PersonId,
    pub(crate) request: workspace_ids::RequestId,
}

impl SessionRegistrationPort for SideRegistration {
    fn validate_launch_link(&self) -> Result<(), RegistrationFailure> {
        self.registration
            .validate_launch_link()
            .map_err(|error| project_failure(error, false))
    }
    fn unsupported_program(&self) -> RegistrationFailure {
        project_failure(registration::RegistrationFailure::UnsupportedProgram, false)
    }
    fn register_opening(
        self: Box<Self>,
        target: SessionRef,
        stopped: &CancellationToken,
    ) -> BoxFuture<'_, Result<(), RegistrationFailure>> {
        Box::pin(async move {
            self.registration
                .register_side_opening(target, stopped, self.parent, self.owner, self.request)
                .await
                .map_err(|e| project_failure(e, stopped.is_cancelled()))
        })
    }
}
