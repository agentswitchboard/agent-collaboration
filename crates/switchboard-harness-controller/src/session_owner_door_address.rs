//! Inherent command methods on `SessionOwnerAddress`.

use super::{OwnerDeliveryHandle, OwnerDoorError, SessionOwnerAddress};
use crate::session_owner_calls::{CancelReceipt, CancelTarget, OwnedSettlement};
use provider_session_machines::{
    ProviderSettingsCatalog,
    harness_lifecycle::{CatalogueFact, CatalogueRequest, ReservedReply},
    session_lifecycle_machine::{LoadAttempt, RestoreVia},
    session_owner::{
        OwnerEvent, OwnerInput, PromptAdmission, SessionOwnerCommand, SessionOwnerRejection,
        SessionSnapshot, owner_recovery::PendingReplyKind,
    },
};
use session_event_model::PreparedPrompt;
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

impl SessionOwnerAddress {
    pub async fn cancel_turn(
        &self,
        generation: provider_session_machines::SessionGeneration,
        turn: provider_session_machines::session_turn_machine::TurnId,
    ) -> Result<CancelReceipt, OwnerDoorError> {
        self.cancel(
            CancelTarget::Turn(generation, turn),
            SessionOwnerCommand::CancelTurn { generation, turn },
        )
        .await
    }

    test_visible! {
        pub(crate) async fn cancel_operation(&self, operation: Uuid) -> Result<CancelReceipt, OwnerDoorError> {
            self.cancel(
                CancelTarget::Operation(operation),
                SessionOwnerCommand::CancelOperation { target: operation },
            )
            .await
        }
    }

    async fn cancel(
        &self,
        target: CancelTarget,
        command: SessionOwnerCommand,
    ) -> Result<CancelReceipt, OwnerDoorError> {
        let receipt = self
            .calls
            .expect_cancel(target)
            .ok_or(OwnerDoorError::Mailbox(
                crate::session_owner_task::OwnerMailboxUnavailable::Busy,
            ))?;
        if let Err(error) = self.admit(command).await {
            self.calls.forget_cancel(target);
            return Err(error);
        }
        receipt.await.map_err(|_| OwnerDoorError::OwnerStopped)
    }

    test_visible! {
        pub(crate) fn report_event(
            &self,
            event: OwnerEvent,
        ) -> Result<(), crate::session_owner_task::OwnerTaskError> {
            let completion = self
                .owner
                .handle
                .completion_port()
                .reserve(self.owner.address)?;
            completion.send(event);
            Ok(())
        }
    }

    #[must_use]
    pub fn snapshots(&self) -> watch::Receiver<SessionSnapshot> {
        self.owner.handle.snapshots()
    }

    pub async fn catalog(&self) -> Option<ProviderSettingsCatalog> {
        let snapshot = self.snapshots();
        let provider_session_machines::session_lifecycle_machine::SessionLifecycle::Live {
            generation,
        } = snapshot.borrow().lifecycle
        else {
            return None;
        };
        let (reply, received) = oneshot::channel();
        self.provider
            .model_catalogue(
                CatalogueRequest::Session {
                    owner: self.owner.address,
                    run: generation,
                },
                Box::new(SessionCatalogueReply(reply)),
            )
            .ok()?;
        match received.await.ok()? {
            CatalogueFact::Reported(record) => Some(ProviderSettingsCatalog::from_record(record)),
            CatalogueFact::Unavailable(_) => None,
        }
    }

    pub async fn cancel_queued(
        &self,
        input: session_event_model::InputId,
    ) -> Result<(), OwnerDoorError> {
        let generation = match self.snapshots().borrow().lifecycle {
            provider_session_machines::session_lifecycle_machine::SessionLifecycle::Live {
                generation,
            }
            | provider_session_machines::session_lifecycle_machine::SessionLifecycle::Loading {
                generation,
                ..
            } => generation,
            _ => return Err(OwnerDoorError::Unavailable),
        };
        self.admit(SessionOwnerCommand::CancelQueued { generation, input })
            .await
    }

    test_visible! {
        pub(crate) async fn restore(
            &self,
            operation: Uuid,
            via: RestoreVia,
        ) -> Result<OwnedSettlement, OwnerDoorError> {
            self.settle(
                operation,
                SessionOwnerCommand::Restore {
                    attempt: LoadAttempt(operation),
                    via,
                },
            )
            .await
        }
    }

    test_visible! {
        pub(crate) async fn restore_explicit(
            &self,
            operation: Uuid,
            via: RestoreVia,
            record: Box<switchboard_session_store_contracts::ProviderSessionRecord>,
        ) -> Result<OwnedSettlement, OwnerDoorError> {
            let attempt = LoadAttempt(operation);
            self.storage.expect_explicit_restore(attempt, record);
            let result = self.restore(operation, via).await;
            self.storage.forget_restore(attempt);
            result
        }
    }

    pub async fn restore_for_delivery(
        &self,
        operation: Uuid,
    ) -> Result<OwnedSettlement, OwnerDoorError> {
        let attempt = LoadAttempt(operation);
        self.storage.expect_delivery_restore(attempt);
        let result = self.restore(operation, RestoreVia::Load).await;
        self.storage.forget_restore(attempt);
        result
    }

    pub async fn join_restore(
        &self,
        operation: Uuid,
        run: provider_session_machines::session_owner::RunAttempt<LoadAttempt>,
    ) -> Result<provider_session_machines::session_owner::RestoreResult, OwnerDoorError> {
        let reply = self.calls.expect_restore(operation, run);
        if let Err(error) = self
            .admit(SessionOwnerCommand::DependOnRestore { operation, run })
            .await
            && !matches!(error, OwnerDoorError::OwnerStopped)
        {
            self.calls.release_operation(operation);
            return self
                .snapshots()
                .borrow()
                .last_restore
                .clone()
                .filter(|result| result.attempt == run)
                .ok_or(error);
        }
        reply.await.map_err(|_| OwnerDoorError::OwnerStopped)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn submit_input(
        &self,
        input: OwnerInput,
        content: PreparedPrompt,
        admission: PromptAdmission,
    ) -> Result<OwnedSettlement, OwnerDoorError> {
        let command = prompt_with_requirements(input.clone(), admission, &content);
        self.calls.insert_content(&input, content);
        let result = self.settle(input.operation, command).await;
        if result.is_err() {
            self.calls.release_input(&input.input);
        }
        result
    }

    test_visible! {
        pub(crate) fn remember_approval(
            &self,
            input: session_event_model::InputId,
            context: crate::ExternalProviderApprovalContext,
        ) {
            self.calls.remember_approval(input, context);
        }
    }

    pub(crate) fn remember_notice(
        &self,
        input: session_event_model::InputId,
        notice: crate::session_owner_notice::NoticeWriterTake,
    ) {
        self.calls.remember_notice(input, notice);
    }

    test_visible! {
        pub(crate) async fn start_delivery(
            &self,
            input: OwnerInput,
            content: PreparedPrompt,
            command: SessionOwnerCommand,
        ) -> Result<OwnerDeliveryHandle, OwnerDoorError> {
            self.start_delivery_with_evidence(input, content, command, None, None, None)
                .await
        }
    }

    pub(crate) async fn start_delivery_with_evidence(
        &self,
        input: OwnerInput,
        content: PreparedPrompt,
        command: SessionOwnerCommand,
        evidence: Option<crate::session_owner_delivery_evidence::OwnerDeliveryEvidence>,
        cold_restore: Option<LoadAttempt>,
        fence: Option<crate::session_owner_task::SubmissionFence>,
    ) -> Result<OwnerDeliveryHandle, OwnerDoorError> {
        use provider_session_machines::session_owner::DeliveryInput;

        let command = match command {
            SessionOwnerCommand::Prompt { input, admission } => {
                prompt_with_requirements(input, admission, &content)
            }
            SessionOwnerCommand::Steer { .. } | SessionOwnerCommand::SteerExisting { .. }
                if !content.selected_skills().is_empty() =>
            {
                self.calls.release_input(&input.input);
                return Err(OwnerDoorError::Refused {
                    rejection: SessionOwnerRejection::Refused(
                        provider_session_machines::session_owner::SessionOwnerRefusal::SkillSelectionChanged,
                    ),
                    snapshot: None,
                });
            }
            command => command,
        };
        let command = if let Some(attempt) = cold_restore {
            let record_evidence = evidence.is_some();
            if let Some(evidence) = evidence {
                self.calls
                    .expect_delivery_evidence(input.operation, evidence);
            }
            self.storage.expect_delivery_restore(attempt);
            SessionOwnerCommand::QueueColdDelivery {
                input: input.clone(),
                attempt,
                selected: content.selected_skills().to_vec(),
                record_evidence,
            }
        } else if let Some(evidence) = evidence {
            let delivery = match command {
                SessionOwnerCommand::Prompt { admission, .. } => DeliveryInput::Prompt {
                    admission,
                    selected: Vec::new(),
                },
                SessionOwnerCommand::PromptWithSkills {
                    admission,
                    selected,
                    ..
                } => DeliveryInput::Prompt {
                    admission,
                    selected,
                },
                SessionOwnerCommand::Steer {
                    supported, origin, ..
                } => DeliveryInput::Steer { supported, origin },
                _ => return Err(OwnerDoorError::Unavailable),
            };
            self.calls
                .expect_delivery_evidence(input.operation, evidence);
            SessionOwnerCommand::PlaceDelivery {
                input: input.clone(),
                delivery,
            }
        } else {
            command
        };
        self.calls.insert_content(&input, content);
        let terminal = self
            .calls
            .expect_settlement_with_kind(input.operation, PendingReplyKind::Input);
        let accepted = self.calls.expect_acceptance(input.operation);
        let admission = self.admit_with_fence(command, fence).await;
        #[cfg(any(test, feature = "test-support"))]
        let (admission, ack_finished) = match self.preparation_fixture.take_delivery_ack_pause() {
            Some(pause) => pause.resolve(admission).await,
            None => (admission, None),
        };
        let result = match admission {
            // The failed-owner recovery still owns these records. Its writer
            // evidence decides what reached the provider even if the task
            // stopped before sending the admission acknowledgement.
            Ok(()) | Err(OwnerDoorError::OwnerStopped) => {
                Ok(OwnerDeliveryHandle { accepted, terminal })
            }
            Err(error) => {
                if let Some(attempt) = cold_restore {
                    self.storage.forget_restore(attempt);
                }
                self.calls.release_input(&input.input);
                self.calls.release_operation(input.operation);
                Err(error)
            }
        };
        #[cfg(any(test, feature = "test-support"))]
        if let Some(finished) = ack_finished {
            let _test_withdrew_probe = finished.send(());
        }
        result
    }

    pub(crate) fn defer_queued_admission(
        &self,
        admission: switchboard_session_store_contracts::ProviderOperationAdmission,
    ) -> Result<(), crate::session_store_lane::SessionStoreOfferError> {
        self.storage
            .defer_queued_admission(self.owner.address.incarnation, admission)
    }

    pub(crate) fn release_queued_admission(&self, operation: &collaboration_protocol::OperationId) {
        self.storage
            .release_queued_admission(self.owner.address.incarnation, operation);
    }

    test_visible! {
        pub(crate) fn expect_confirmed_setting(
            &self,
            setting: provider_session_machines::session_owner::OwnerSetting,
            asked: String,
        ) {
            self.storage.expect_confirmed_setting(setting, asked);
        }
    }

    test_visible! {
        pub(crate) async fn settle(
            &self,
            operation: Uuid,
            command: SessionOwnerCommand,
        ) -> Result<OwnedSettlement, OwnerDoorError> {
            let kind = PendingReplyKind::from_command(&command, &self.snapshots().borrow());
            let answer = self.calls.expect_settlement_with_kind(operation, kind);
            match self.admit(command).await {
                Ok(()) | Err(OwnerDoorError::OwnerStopped) => {
                    answer.await.map_err(|_| OwnerDoorError::OwnerStopped)
                }
                Err(error) => {
                    self.calls.release_operation(operation);
                    Err(error)
                }
            }
        }
    }

    #[cfg(all(debug_assertions, any(test, feature = "test-support")))]
    pub fn expect_work_settlement_for_test(
        &self,
        operation: Uuid,
    ) -> oneshot::Receiver<OwnedSettlement> {
        self.calls.expect_settlement(operation)
    }

    test_visible! {
        pub(crate) async fn admit(&self, command: SessionOwnerCommand) -> Result<(), OwnerDoorError> {
            self.admit_with_fence(command, None).await
        }
    }

    async fn admit_with_fence(
        &self,
        command: SessionOwnerCommand,
        fence: Option<crate::session_owner_task::SubmissionFence>,
    ) -> Result<(), OwnerDoorError> {
        let accepted = match fence {
            Some(fence) => {
                self.owner
                    .handle
                    .try_submit_fenced(self.owner.address, command, fence)?
            }
            None => self.owner.handle.try_submit(self.owner.address, command)?,
        };
        accepted
            .await
            .map_err(|_| OwnerDoorError::OwnerStopped)?
            .map_err(|refusal| {
                if refusal.fenced {
                    OwnerDoorError::Unavailable
                } else {
                    OwnerDoorError::Refused {
                        rejection: refusal.rejection,
                        snapshot: Some(refusal.snapshot),
                    }
                }
            })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_completion_capacity(&self) -> Vec<crate::session_owner_task::OwnerCompletion> {
        let port = self.owner.handle.completion_port();
        std::iter::from_fn(|| port.reserve(self.owner.address).ok()).collect()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn wait_for_recovery_replies(&self) {
        self.calls.wait_for_replies().await;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_provider_writer_capacity(&self) -> Option<Box<dyn Send>> {
        self.hold_writer_capacity.as_ref().map(|hold| hold())
    }
}

struct SessionCatalogueReply(oneshot::Sender<CatalogueFact>);

impl ReservedReply<CatalogueFact> for SessionCatalogueReply {
    fn send(self: Box<Self>, fact: CatalogueFact) {
        let _caller_gone = self.0.send(fact);
    }
}

fn prompt_with_requirements(
    input: OwnerInput,
    admission: PromptAdmission,
    content: &PreparedPrompt,
) -> SessionOwnerCommand {
    if content.selected_skills().is_empty() {
        SessionOwnerCommand::Prompt { input, admission }
    } else {
        SessionOwnerCommand::PromptWithSkills {
            input,
            admission,
            selected: content.selected_skills().to_vec(),
        }
    }
}
