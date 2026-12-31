//! Keep a provisional live opening while its one Register answer is resolved.

use super::{
    LIVE_REGISTRATION_RETRY, ProviderSessionRegistration, RegistrationFailure,
    attachment_uses_enrollment, attachment_uses_link,
    registration_state::{RegisterFailure, RegistrationEndDuty, SaveDisposition, save_disposition},
    replacement_for,
};
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{EndSessionTarget, RouterEndCause};
use std::time::Duration;
use switchboard_message_system::RegisteredWorkLink;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationState, ProviderSessionEnding,
};
use tokio_util::sync::CancellationToken;

impl ProviderSessionRegistration {
    /// Observe the decision to wait for an eligible link without holding up the End.
    #[cfg(any(test, feature = "test-support"))]
    pub fn observe_end_link_wait_for_test(
        &self,
    ) -> tokio::sync::watch::Receiver<Option<SessionRef>> {
        self.end_waiting_for_link.subscribe()
    }

    pub(super) async fn resolve_live_initial(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        registration: Result<workspace_ids::CentralSessionId, RegisterFailure>,
        stopped: &CancellationToken,
    ) -> Result<workspace_ids::CentralSessionId, RegistrationFailure> {
        let duty = match registration {
            Ok(id) => return Ok(id),
            Err(RegisterFailure::Refused(failure)) => return Err(failure),
            Err(RegisterFailure::KeyUnavailableBeforeSend) => {
                return Err(RegistrationFailure::Store);
            }
            Err(RegisterFailure::EndPending(duty)) => duty,
            Err(RegisterFailure::VerifySaved(expected)) => loop {
                let deadline = self.clock.monotonic_now().after(LIVE_REGISTRATION_RETRY);
                tokio::select! {
                    biased;
                    () = stopped.cancelled() => return Err(RegistrationFailure::LinkChanged),
                    () = self.clock.sleep_until(deadline) => {},
                }
                let reopen = async {
                    self.store
                        .lock()
                        .await
                        .reopen_registration_state(target)
                        .await
                };
                let state = tokio::select! {
                    biased;
                    () = stopped.cancelled() => return Err(RegistrationFailure::LinkChanged),
                    state = reopen => state,
                };
                let Ok(state) = state else { continue };
                match save_disposition(state, attachment, &expected) {
                    SaveDisposition::Committed => {
                        let cred = self
                            .credentials
                            .lock()
                            .await
                            .reopen_session_credential_by_central_id(&expected.central_session_id)
                            .await;
                        match cred {
                            Ok(Some(_)) => {
                                self.ensure_session_header(
                                    target,
                                    attachment,
                                    &expected.central_session_id,
                                )
                                .await;
                                return Ok(expected.central_session_id);
                            }
                            Ok(None) => {
                                break RegistrationEndDuty::UncommittedBinding(
                                    expected.central_session_id,
                                );
                            }
                            Err(_) => continue,
                        }
                    }
                    SaveDisposition::Launched => {
                        self.delete_credential_for(target, Some(&expected.central_session_id))
                            .await;
                        break RegistrationEndDuty::UncommittedBinding(expected.central_session_id);
                    }
                    SaveDisposition::Other => {
                        self.delete_credential_for(target, Some(&expected.central_session_id))
                            .await;
                        return Err(RegistrationFailure::Store);
                    }
                }
            },
        };
        let failure = match &duty {
            RegistrationEndDuty::UncommittedBinding(_) => RegistrationFailure::Store,
            RegistrationEndDuty::PossiblyWritten { .. } => RegistrationFailure::PossiblySent,
        };
        self.finish_live_end(target, attachment, duty, stopped)
            .await?;
        Err(failure)
    }

    pub(super) async fn finish_live_end(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        duty: RegistrationEndDuty,
        stopped: &CancellationToken,
    ) -> Result<(), RegistrationFailure> {
        let (excluded_link, end_target, enrollment_ending) = match duty {
            RegistrationEndDuty::UncommittedBinding(central_session_id) => (
                None,
                EndSessionTarget::CentralId {
                    session_id: central_session_id.clone(),
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
                },
                ProviderSessionEnding::EnrollmentEnded { central_session_id },
            ),
            RegistrationEndDuty::PossiblyWritten {
                originating_link,
                agent_session_id,
            } => (
                Some(originating_link),
                EndSessionTarget::Address { agent_session_id },
                ProviderSessionEnding::Unbound,
            ),
        };
        // Only shutdown cancels this duty, including a blocked local write.
        tokio::select! {
            biased;
            () = stopped.cancelled() => Err(RegistrationFailure::LinkChanged),
            () = self.resolve_end(target, attachment, excluded_link, end_target, enrollment_ending) => Ok(()),
        }
    }

    async fn resolve_end(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        excluded_link: Option<RegisteredWorkLink>,
        end_target: EndSessionTarget,
        enrollment_ending: ProviderSessionEnding,
    ) {
        let mut retry_link = None;
        let mut attempts = 0;
        let mut local_delay = LIVE_REGISTRATION_RETRY;
        loop {
            let current = self.registered_link().ok();
            let enrollment_already_ended = self.exact_enrollment_ended(attachment);
            // An End by address must follow retirement of the attempt that
            // may have written Register, even when that attempt still looks ready.
            let eligible = current
                .as_ref()
                .filter(|link| Some(*link) != excluded_link.as_ref());
            let delay = match self
                .try_end_live_launch(
                    target,
                    attachment,
                    &end_target,
                    &enrollment_ending,
                    eligible,
                )
                .await
            {
                EndProgress::Finished => return,
                EndProgress::RetryLocal => {
                    let wait = local_delay;
                    local_delay = (local_delay * 2).min(Duration::from_secs(60));
                    Some(wait)
                }
                EndProgress::WaitForLink => {
                    #[cfg(any(test, feature = "test-support"))]
                    if eligible.is_none() {
                        let _notified = self.end_waiting_for_link.send(Some(target.clone()));
                    }
                    None
                }
                EndProgress::Unanswered => {
                    if retry_link.as_ref() != eligible {
                        attempts = 0;
                        retry_link = eligible.cloned();
                    }
                    attempts += 1;
                    match attempts {
                        1 => Some(LIVE_REGISTRATION_RETRY),
                        2 => Some(LIVE_REGISTRATION_RETRY * 2),
                        3 => Some(LIVE_REGISTRATION_RETRY * 4),
                        _ => {
                            tracing::warn!(
                                "End still unanswered after four attempts, waiting for a new registered link"
                            );
                            None
                        }
                    }
                }
            };
            let ready = async {
                match self
                    .calls
                    .next_registered_link(current.as_ref().or(excluded_link.as_ref()))
                    .await
                {
                    Some(Ok(_)) => {}
                    Some(Err(_))
                        if !enrollment_already_ended && self.exact_enrollment_ended(attachment) => {
                    }
                    _ => std::future::pending().await,
                }
            };
            if let Some(wait) = delay {
                tokio::select! {
                    biased;
                    () = ready => {},
                    () = self.clock.sleep_until(self.clock.monotonic_now().after(wait)) => {},
                }
            } else {
                ready.await;
            }
        }
    }

    async fn try_end_live_launch(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        end_target: &EndSessionTarget,
        enrollment_ending: &ProviderSessionEnding,
        current: Option<&RegisteredWorkLink>,
    ) -> EndProgress {
        let mut store = self.store.lock().await;
        match store.provider_registration_state(target).await {
            Ok(Some(ProviderRegistrationState::Launched {
                attachment: saved, ..
            })) if &saved == attachment => {}
            Ok(Some(ProviderRegistrationState::Registered {
                attachment: saved,
                binding,
            })) if &saved == attachment
                && matches!(
                    end_target,
                    EndSessionTarget::CentralId {
                        session_id,
                        attachment_generation: _,
                    } if session_id == &binding.central_session_id
                ) =>
            {
                if self
                    .credentials
                    .lock()
                    .await
                    .delete_session_credential(&binding.central_session_id)
                    .await
                    .is_err()
                {
                    return EndProgress::RetryLocal;
                }
            }
            // The duty only owns the original launched row or its committed binding
            // whose credential could not be verified in credentials.sqlite.
            Ok(_) => return EndProgress::Finished,
            Err(_) => return EndProgress::RetryLocal,
        }
        if self.exact_enrollment_ended(attachment)
            || current.is_some_and(|link| replacement_for(attachment, link))
        {
            let central_for_delete = match enrollment_ending {
                ProviderSessionEnding::Unbound => None,
                ProviderSessionEnding::EnrollmentEnded { central_session_id }
                | ProviderSessionEnding::Settled {
                    central_session_id, ..
                } => Some(central_session_id),
            };
            self.delete_credential_for(target, central_for_delete).await;
            let ok = store
                .settle_provider_registration(target, attachment, enrollment_ending, self.now_ms())
                .await
                .is_ok();
            if ok {
                self.forget_registration(target);
            }
            return if ok {
                EndProgress::Finished
            } else {
                EndProgress::RetryLocal
            };
        }
        drop(store);
        let Some(link) = current.filter(|link| attachment_uses_link(attachment, link)) else {
            return EndProgress::WaitForLink;
        };
        let Ok(ending) = self
            .request_end(
                link,
                target,
                attachment,
                end_target.clone(),
                RouterEndCause::GivenUp {},
            )
            .await
        else {
            return EndProgress::Unanswered;
        };
        // Once Central has answered, retry only the durable local transition.
        let mut delay = LIVE_REGISTRATION_RETRY;
        loop {
            match self
                .settle_central_ending(target, attachment, &ending)
                .await
            {
                Ok(_) | Err(RegistrationFailure::Authority) => return EndProgress::Finished,
                Err(_) => {
                    self.clock
                        .sleep_until(self.clock.monotonic_now().after(delay))
                        .await;
                    delay = (delay * 2).min(Duration::from_secs(60));
                }
            }
        }
    }

    fn exact_enrollment_ended(&self, attachment: &ProviderRegistrationAttachment) -> bool {
        self.calls
            .ended_enrollment()
            .is_some_and(|ending| attachment_uses_enrollment(attachment, &ending))
    }
}

enum EndProgress {
    Finished,
    RetryLocal,
    WaitForLink,
    Unanswered,
}

#[cfg(test)]
#[path = "provider_live_save_resolution_test.rs"]
mod tests;
