//! Authority attached to a session by the composing Host.
pub type ApprovalRunKey = (
    provider_session_machines::session_owner::OwnerIncarnation,
    provider_session_machines::SessionGeneration,
);
use collaboration_protocol::{ConversationOperationFailureKind, SessionRef};
use futures_util::future::BoxFuture;
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
#[error("workspace plugins are unavailable")]
pub struct WorkspacePluginsUnavailable;

/// The Host resolves local plugins from the admitted workspace or the session's saved registration.
pub trait WorkspacePluginResolver: Send + Sync {
    fn paths<'a>(
        &'a self,
        workspace: &'a workspace_ids::WorkspaceId,
    ) -> BoxFuture<'a, Result<Vec<std::path::PathBuf>, WorkspacePluginsUnavailable>>;

    fn restore_paths<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> BoxFuture<'a, Result<Vec<std::path::PathBuf>, WorkspacePluginsUnavailable>>;
}

pub trait SessionApprovalHookPort: Send + Sync {
    fn bind_session_run(&self, target: &SessionRef, id: String, run: ApprovalRunKey);
    fn retire_session(&self, target: &SessionRef, id: &str);
    fn close_session_run(&self, target: &SessionRef, id: &str, run: &ApprovalRunKey) -> bool;
}

/// What the caller can conclude when registering a new session fails.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegistrationDisposition {
    CentralRefused,
    Stopping,
    NotKept,
}

#[derive(Clone, Debug)]
pub struct RegistrationFailure {
    pub disposition: RegistrationDisposition,
    pub kind: ConversationOperationFailureKind,
    pub diagnostic: String,
    pub message: &'static str,
}

/// A single-use launch, already admitted for this exact request.
pub trait SessionRegistrationPort: Send {
    fn validate_launch_link(&self) -> Result<(), RegistrationFailure>;
    fn unsupported_program(&self) -> RegistrationFailure;
    fn register_opening(
        self: Box<Self>,
        target: SessionRef,
        stopped: &CancellationToken,
    ) -> BoxFuture<'_, Result<(), RegistrationFailure>>;
}

/// Called when the agent has named a new session and before its row is stored anywhere,
/// so that nobody can see the row of a session that has no place on a worker.
pub type PlaceCreatedSession = std::sync::Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

pub type ProviderLaunchRegistration = Box<dyn SessionRegistrationPort>;
pub trait ReservationHandle: Send + Sync {
    fn id(&self) -> uuid::Uuid;
    fn record_pin(&self, session: String) -> bool;
    fn commit_to_live_session(&self);
}
