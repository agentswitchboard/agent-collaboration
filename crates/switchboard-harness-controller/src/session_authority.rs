//! Authority attached to a session by the composing Host.
pub type ApprovalRunKey = (
    provider_session_machines::session_owner::OwnerIncarnation,
    provider_session_machines::SessionGeneration,
);
use collaboration_protocol::{ConversationOperationFailureKind, SessionRef};
use futures_util::future::BoxFuture;
use tokio_util::sync::CancellationToken;

pub trait SessionApprovalHookPort: Send + Sync {
    fn bind_session_run(&self, target: &SessionRef, id: String, run: ApprovalRunKey);
    fn retire_session(&self, target: &SessionRef, id: &str);
    fn close_session_run(&self, target: &SessionRef, id: &str, run: &ApprovalRunKey) -> bool;
}

#[derive(Clone, Debug)]
pub struct RegistrationFailure {
    pub kind: ConversationOperationFailureKind,
    pub diagnostic: String,
    pub message: &'static str,
}

/// Await this duty if the caller does not accept a registered fork.
pub type GiveUpFork<'a> = BoxFuture<'a, ()>;

/// A single-use launch, already admitted for this exact request.
pub trait SessionRegistrationPort: Send {
    fn validate_launch_link(&self) -> Result<(), RegistrationFailure>;
    fn unsupported_program(&self) -> RegistrationFailure;
    fn register_fork(
        self: Box<Self>,
        target: SessionRef,
        stopped: &CancellationToken,
    ) -> BoxFuture<'_, Result<GiveUpFork<'_>, RegistrationFailure>>;
    fn register_opening(
        self: Box<Self>,
        target: SessionRef,
        stopped: &CancellationToken,
    ) -> BoxFuture<'_, Result<(), RegistrationFailure>>;
}

pub type ProviderLaunchRegistration = Box<dyn SessionRegistrationPort>;
pub trait ReservationHandle: Send + Sync {
    fn id(&self) -> uuid::Uuid;
    fn record_pin(&self, session: String) -> bool;
    fn commit_to_live_session(&self);
}
