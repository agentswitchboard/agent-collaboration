//! Bind controller lifetimes to the Mac's existing registration and custody owners.
use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use switchboard_harness_controller::session_authority::ApprovalRunKey;
use switchboard_harness_controller::session_authority::{
    GiveUpFork, RegistrationFailure, ReservationHandle, SessionApprovalHookPort,
    SessionRegistrationPort,
};
use switchboard_session_registration as registration;
use tokio_util::sync::CancellationToken;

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

fn project_failure(failure: registration::RegistrationFailure) -> RegistrationFailure {
    RegistrationFailure {
        kind: failure.failure_kind(),
        diagnostic: failure.diagnostic(),
        message: failure.message(),
    }
}
pub(crate) struct LaunchRegistration(pub(crate) registration::ProviderLaunchRegistration);
impl SessionRegistrationPort for LaunchRegistration {
    fn validate_launch_link(&self) -> Result<(), RegistrationFailure> {
        self.0.validate_launch_link().map_err(project_failure)
    }
    fn unsupported_program(&self) -> RegistrationFailure {
        project_failure(registration::RegistrationFailure::UnsupportedProgram)
    }
    fn register_fork(
        self: Box<Self>,
        target: SessionRef,
        stopped: &CancellationToken,
    ) -> BoxFuture<'_, Result<GiveUpFork<'_>, RegistrationFailure>> {
        Box::pin(async move {
            let fork = self
                .0
                .register_fork(target, stopped)
                .await
                .map_err(project_failure)?;
            let duty: GiveUpFork<'_> = Box::pin(fork.give_up(stopped));
            Ok(duty)
        })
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
                .map_err(project_failure)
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
