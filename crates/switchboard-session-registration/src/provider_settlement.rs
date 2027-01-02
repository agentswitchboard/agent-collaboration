//! End and EndedSessionsSince finish the same durable transition. Only a
//! registered row with a matching credential can acquire a history generation.
use super::{ProviderSessionRegistration, RegistrationFailure, attachment_matches_credential};
use collaboration_protocol::SessionRef;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationState, ProviderSessionEnding,
};
use workspace_ids::AttachmentGeneration;

impl ProviderSessionRegistration {
    pub(super) async fn settle_central_ending(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        ending: &ProviderSessionEnding,
    ) -> Result<bool, RegistrationFailure> {
        let mut store = self.store.lock().await;
        let central_id = match ending {
            ProviderSessionEnding::Settled {
                central_session_id, ..
            } => Some(central_session_id),
            ProviderSessionEnding::Unbound => None,
            ProviderSessionEnding::EnrollmentEnded { .. } => {
                return Err(RegistrationFailure::Authority);
            }
        };
        let registered = match store
            .provider_registration_state(target)
            .await
            .map_err(|_| RegistrationFailure::Store)?
        {
            Some(ProviderRegistrationState::Registered {
                attachment: saved,
                binding,
            }) if &saved == attachment && Some(&binding.central_session_id) == central_id => true,
            Some(ProviderRegistrationState::Launched {
                attachment: saved, ..
            }) if &saved == attachment => false,
            Some(ProviderRegistrationState::Ended {
                attachment: saved,
                ending: prior,
            }) if &saved == attachment && &prior == ending => return Ok(false),
            _ => return Err(RegistrationFailure::Authority),
        };

        let mut credentials = self.credentials.lock().await;
        if let Some(id) = central_id {
            if registered
                && let Some(row) = credentials
                    .lookup_session_credential_by_central_id(id)
                    .await
                    .map_err(|_| RegistrationFailure::Store)?
                && attachment_matches_credential(&row, target, attachment)
            {
                let generation = AttachmentGeneration::try_from(row.attachment_generation)
                    .map_err(|_| RegistrationFailure::Store)?;
                store
                    .save_attachment_generation(target, attachment, id, generation, self.now_ms())
                    .await
                    .map_err(|_| RegistrationFailure::Store)?;
            }
            credentials
                .delete_session_credential(id)
                .await
                .map_err(|_| RegistrationFailure::Store)?;
        }
        let agent_id = String::from(target.session_id.clone())
            .try_into()
            .map_err(|_| RegistrationFailure::Authority)?;
        credentials
            .delete_session_credential_by_agent_session_id(&agent_id)
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        drop(credentials);
        #[cfg(any(test, feature = "test-support"))]
        self.after_credential_delete.reached().await;
        let changed = store
            .settle_provider_registration(target, attachment, ending, self.now_ms())
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        if changed {
            self.forget_registration(target);
            self.read_custody.checked(target);
            if matches!(
                ending,
                ProviderSessionEnding::Settled {
                    settlement:
                        switchboard_session_store_contracts::StoredSessionSettlement::Ended {
                            cause:
                                switchboard_session_store_contracts::StoredEndCause::EndedForGood {},
                            ..
                        },
                    ..
                }
            ) {
                store
                    .dispose_side_children(target, self.now_ms())
                    .await
                    .map_err(|_| RegistrationFailure::Store)?;
            }
        }
        Ok(changed)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl ProviderSessionRegistration {
    pub fn hold_after_credential_delete_for_test(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.after_credential_delete.hold()
    }

    pub fn hold_before_archive_for_test(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.before_archive.hold()
    }

    pub fn hold_end_reply_for_test(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        self.before_end_delivery.hold()
    }
    pub fn end_calls_for_test(&self) -> usize {
        self.end_calls.load(std::sync::atomic::Ordering::Relaxed)
    }
}

#[cfg(test)]
#[path = "provider_settlement_test.rs"]
mod tests;
