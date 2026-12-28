//! Resolve a running Session turn, then use the operation-bound cancel path.

use super::{
    OperationId, ProviderAcpDeliveryRoute, ProviderConversationBackend, ProviderIdentity,
    SessionRef,
};
use collaboration_contracts::CancelTurn;
use collaboration_protocol::{
    ConversationCancelRequest, ConversationOperationFailureKind, ConversationOperationSubmission,
};
use provider_session_machines::session_turn_machine::SessionTurn;

#[derive(Debug, thiserror::Error)]
pub enum ProviderCancelActiveTurnError {
    #[error("provider Session not found")]
    SessionNotFound,
    #[error("noActiveTurn")]
    NoActiveTurn,
    #[error("expected active turn id `{expected}` but found `{actual}`")]
    TurnMismatch { expected: String, actual: String },
    #[error("provider Session is unavailable")]
    Unavailable,
    #[error("provider cancel operation failed")]
    Operation(Box<collaboration_protocol::ConversationOperationFailure>),
}

impl ProviderAcpDeliveryRoute {
    pub async fn cancel_active_turn(
        &self,
        target: SessionRef,
        actor: ProviderIdentity,
        turn: CancelTurn,
    ) -> Result<ConversationOperationSubmission, ProviderCancelActiveTurnError> {
        if !self.serves(&target) {
            return Err(ProviderCancelActiveTurnError::SessionNotFound);
        }
        let record = self
            .store
            .lock()
            .await
            .session_record(&target)
            .await
            .map_err(|_| ProviderCancelActiveTurnError::Unavailable)?
            .ok_or(ProviderCancelActiveTurnError::SessionNotFound)?;
        // Resolve the turn and its operation together. A successor cannot inherit
        // a cancellation if the owner advances before the supervisor receives it.
        let snapshot = self
            .supervisor
            .owner_session_snapshot(&target)
            .ok_or(ProviderCancelActiveTurnError::NoActiveTurn)?;
        let SessionTurn::Running { turn: running } = snapshot.turn else {
            return Err(ProviderCancelActiveTurnError::NoActiveTurn);
        };
        let actual = running.0.to_string();
        if let Some(expected) = turn.mismatched_name(&actual) {
            return Err(ProviderCancelActiveTurnError::TurnMismatch { expected, actual });
        }
        let target_operation_id = snapshot
            .foreground
            .filter(|input| input.turn == running)
            .and_then(|input| OperationId::try_from(input.operation.to_string()).ok())
            .ok_or(ProviderCancelActiveTurnError::NoActiveTurn)?;
        let binding = self
            .supervisor
            .binding(&target.endpoint)
            .ok_or(ProviderCancelActiveTurnError::Unavailable)?;
        self.supervisor
            .cancel(ConversationCancelRequest {
                operation_id: OperationId::generate(),
                target_operation_id,
                target,
                generation: Some(binding.generation),
                requested_by: actor,
                approver: record.approver,
            })
            .await
            .map_err(|failure| {
                if failure.kind == ConversationOperationFailureKind::NotFound {
                    ProviderCancelActiveTurnError::NoActiveTurn
                } else {
                    ProviderCancelActiveTurnError::Operation(Box::new(failure))
                }
            })
    }
}
