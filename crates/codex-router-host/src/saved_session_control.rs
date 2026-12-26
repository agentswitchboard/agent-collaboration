//! Bridge a fenced command to the same saved control used by the conversation API.
use super::{HostSessionCommandAdapter, SessionLogKey, provider_session};
use crate::external_provider_supervisor::SessionControlRequest;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationOperationFailure,
    ConversationOperationFailureKind as Kind, ConversationOperationSettlement as Settlement,
    ConversationOperationWaitOutput as Output, ConversationOperationWaitRequest,
    ConversationReopenRequest, OperationId, PositiveSeconds, ProviderOperationEffect,
};
use switchboard_session_command_service::{ControlOutcome, SessionControl};
use switchboard_session_payloads::CommandRefusalCode as Reason;

fn control_failure(failure: &ConversationOperationFailure) -> ControlOutcome {
    if failure.effect != ProviderOperationEffect::None {
        return ControlOutcome::Lost;
    }
    ControlOutcome::Refused(match failure.kind {
        Kind::NotAuthorized | Kind::PermissionRejected => Reason::PermissionWithdrawn,
        Kind::NotFound | Kind::ProviderSessionNotFound => Reason::SessionEnded,
        Kind::SessionArchived => Reason::SessionArchived,
        Kind::SessionClosed => Reason::SessionClosed,
        Kind::OutcomeUnknown => return ControlOutcome::Lost,
        _ => Reason::SessionStateChanged,
    })
}

impl HostSessionCommandAdapter {
    pub(super) async fn apply_saved_control(
        &self,
        session: &SessionLogKey,
        change: SessionControl,
    ) -> ControlOutcome {
        let Some(target) = provider_session(session) else {
            return ControlOutcome::Refused(Reason::HistoryNotRestored);
        };
        let operation_id = OperationId::generate();
        // Central sees the Mac operator. The receipt names the driver whose fence was checked.
        let requested_by = self.local_owner.clone();
        use collaboration_contracts::ProviderConversationBackend;
        use collaboration_service::collaboration_application::SavedSessionChange;
        if self.supervisor.live_binding(&target).is_none()
            && self.supervisor.registration_slot().get().is_some()
        {
            let saved_change = match change {
                SessionControl::Close => SavedSessionChange::Close,
                SessionControl::Reopen => SavedSessionChange::Reopen,
            };
            return match self
                .supervisor
                .save_unbound_control(operation_id, target, requested_by, saved_change)
                .await
            {
                Some(Ok(())) => ControlOutcome::Saved,
                Some(Err(failure)) => control_failure(&failure),
                None => ControlOutcome::Lost,
            };
        }
        let approver = requested_by.clone();
        let request = match change {
            SessionControl::Close => SessionControlRequest::Close(ConversationCloseRequest {
                operation_id: operation_id.clone(),
                target: target.clone(),
                generation: None,
                requested_by,
                approver,
            }),
            SessionControl::Reopen => SessionControlRequest::Reopen(ConversationReopenRequest {
                operation_id: operation_id.clone(),
                target: target.clone(),
                generation: None,
                requested_by,
                approver,
            }),
        };
        let (send, mut saved) = tokio::sync::oneshot::channel();
        if let Err(failure) = self
            .supervisor
            .submit_session_control(request, Some(send))
            .await
        {
            return control_failure(&failure);
        }
        let Ok(timeout_seconds) = PositiveSeconds::try_from(30_u32) else {
            return ControlOutcome::Lost;
        };
        let result = self
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id,
                timeout_seconds,
            })
            .await;
        // Once saved, an agent-side refusal cannot undo the change. Without
        // a registrar the operation itself must confirm this target and action.
        if let Ok(answer) = saved.try_recv() {
            return match answer {
                Ok(()) => ControlOutcome::Saved,
                Err(failure) => control_failure(&failure),
            };
        }
        match result {
            Err(failure) => control_failure(&failure),
            Ok(reply) => match (change, reply.output) {
                (
                    SessionControl::Close,
                    Output::Available {
                        settlement: Settlement::Closed { target: actual, .. },
                    },
                )
                | (
                    SessionControl::Reopen,
                    Output::Available {
                        settlement: Settlement::Reopened { target: actual },
                    },
                ) if actual == target => ControlOutcome::Saved,
                _ => ControlOutcome::Lost,
            },
        }
    }
}
