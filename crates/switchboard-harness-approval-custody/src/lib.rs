//! Per-turn approval leases, pending responses and cancellation across harnesses.
mod approval_cancel_drain;
mod approval_context;
mod approval_drain;
pub mod approval_response_barrier;
mod approval_turn_cancellation;
pub use approval_cancel_drain::OwnerCancelDrainExecutor;
pub use approval_context::ActiveApprovalContext;
pub use approval_drain::OwnerApprovalDrain;
pub use approval_turn_cancellation::{OwnerApprovalBindings, OwnerApprovalLease};
use session_event_model::HarnessRequestPayloads;
use std::sync::Arc;
use switchboard_harness_contracts::{
    OwnerIncarnation, RequestCancellationSignal, RequestFuture, RequestPolicy, SessionGeneration,
    TurnId,
};
use tokio_util::sync::CancellationToken;
type HarnessRequestPolicy<P> = dyn RequestPolicy<P>;

/// A connection owns the waiting requests that these lifecycle events terminate.
pub trait ConnectionApprovalScopeHandle: Clone + Send + Sync + 'static {
    fn emit_session_closed(
        &self,
        session: &str,
        incarnation: Option<OwnerIncarnation>,
        generation: Option<SessionGeneration>,
    );
    fn emit_connection_lost(&self);
    fn emit_reply_handle_unavailable_for_run(
        &self,
        session: &str,
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
    );
    fn emit_turn_stopped(
        &self,
        session: &str,
        incarnation: OwnerIncarnation,
        generation: SessionGeneration,
        turn: TurnId,
    );
}

#[derive(Debug, thiserror::Error)]
pub enum ApprovalCustodyError {
    #[error("provider approval context unavailable")]
    ContextUnavailable,
    #[error("a provider approval context is already active")]
    AlreadyActive,
}

pub fn observe_cancellation(signal: CancellationToken) -> Arc<dyn RequestCancellationSignal> {
    struct TokenObservation(CancellationToken);

    impl RequestCancellationSignal for TokenObservation {
        fn is_cancelled(&self) -> bool {
            self.0.is_cancelled()
        }

        fn cancelled(&self) -> RequestFuture<'_, ()> {
            Box::pin(self.0.cancelled())
        }
    }

    Arc::new(TokenObservation(signal))
}
