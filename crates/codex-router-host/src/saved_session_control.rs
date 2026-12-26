//! Bridge a fenced command to the same saved control used by the conversation API.
use super::{HostSessionCommandAdapter, SessionLogKey, provider_session};
use collaboration_protocol::{
    ConversationCloseRequest, ConversationOperationFailure,
    ConversationOperationFailureKind as Kind, ConversationOperationWaitRequest,
    ConversationReopenRequest, OperationId, PositiveSeconds, ProviderOperationEffect,
    ProviderOperationKind,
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
        let Some(registrar) = self.supervisor.registration_slot().get().cloned() else {
            return ControlOutcome::Refused(Reason::SessionStateChanged);
        };
        let operation_id = OperationId::generate();
        let operation = operation_id.clone();
        let kind = match change {
            SessionControl::Close => ProviderOperationKind::ConversationClose,
            SessionControl::Reopen => ProviderOperationKind::ConversationReopen,
        };
        // Admission checked the person's drive fence. Central knows the Mac operator,
        // while the command receipt retains the person who requested the change.
        let requested_by = self.local_owner.clone();
        let approver = requested_by.clone();
        let (send, mut saved) = tokio::sync::oneshot::channel();
        let save = move |target, actor| async move {
            let result = registrar
                .save_session_control(operation, &target, &actor, kind)
                .await;
            let _ = send.send(match &result {
                Ok(()) => ControlOutcome::Saved,
                Err(failure) => control_failure(failure),
            });
            result
        };
        let submission = match change {
            SessionControl::Close => {
                self.supervisor
                    .close_with_authority(
                        ConversationCloseRequest {
                            operation_id: operation_id.clone(),
                            target,
                            generation: None,
                            requested_by,
                            approver,
                        },
                        save,
                    )
                    .await
            }
            SessionControl::Reopen => {
                self.supervisor
                    .reopen_with_authority(
                        ConversationReopenRequest {
                            operation_id: operation_id.clone(),
                            target,
                            generation: None,
                            requested_by,
                            approver,
                        },
                        save,
                    )
                    .await
            }
        };
        if let Err(failure) = submission {
            return control_failure(&failure);
        }
        let Ok(timeout_seconds) = PositiveSeconds::try_from(30_u32) else {
            return ControlOutcome::Lost;
        };
        // Give the owner time to drain. Once saved, an agent-side refusal cannot undo the close.
        let _ = self
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id,
                timeout_seconds,
            })
            .await;
        saved.try_recv().unwrap_or(ControlOutcome::Lost)
    }
}
