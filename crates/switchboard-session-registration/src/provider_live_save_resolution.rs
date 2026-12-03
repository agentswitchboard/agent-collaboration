//! Keep a provisional live opening while its one Register answer is resolved.

use super::{
    LIVE_REGISTRATION_RETRY, ProviderSessionRegistration, RegistrationFailure,
    attachment_uses_enrollment, attachment_uses_link,
    registration_state::{RegisterFailure, SaveDisposition, save_disposition},
    replacement_for,
};
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{EndSessionTarget, RouterEndCause};
use switchboard_message_system::RegisteredWorkLink;
use switchboard_session_store::{
    ProviderRegistrationAttachment, ProviderRegistrationState, ProviderSessionEnding,
};
use tokio_util::sync::CancellationToken;
use workspace_ids::CentralSessionId;

impl ProviderSessionRegistration {
    pub(super) async fn resolve_live_initial(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        registration: Result<(), RegisterFailure>,
        stopped: &CancellationToken,
    ) -> Result<(), RegistrationFailure> {
        let central_id = match registration {
            Ok(()) => return Ok(()),
            Err(RegisterFailure::Refused(failure)) => return Err(failure),
            Err(RegisterFailure::KeyUnavailableBeforeSend) => {
                return Err(RegistrationFailure::Store);
            }
            Err(RegisterFailure::EndUncommitted(central_id)) => central_id,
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
                    SaveDisposition::Committed => return Ok(()),
                    SaveDisposition::Launched => break expected.central_session_id,
                    SaveDisposition::Other => return Err(RegistrationFailure::Store),
                }
            },
        };
        self.finish_live_uncommitted(target, attachment, central_id, stopped)
            .await?;
        Err(RegistrationFailure::Store)
    }

    async fn finish_live_uncommitted(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        central_id: CentralSessionId,
        stopped: &CancellationToken,
    ) -> Result<(), RegistrationFailure> {
        loop {
            let current = self.registered_link().ok();
            let enrollment_already_ended = self.exact_enrollment_ended(attachment);
            let settle =
                self.try_end_live_launch(target, attachment, &central_id, current.as_ref());
            tokio::select! {
                biased;
                () = stopped.cancelled() => return Err(RegistrationFailure::LinkChanged),
                finished = settle => if finished { return Ok(()); },
            }

            let deadline = self.clock.monotonic_now().after(LIVE_REGISTRATION_RETRY);
            let ready = async {
                match self.calls.next_registered_link(current.as_ref()).await {
                    Some(Ok(_)) => {}
                    Some(Err(_))
                        if !enrollment_already_ended && self.exact_enrollment_ended(attachment) => {
                    }
                    _ => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                () = stopped.cancelled() => return Err(RegistrationFailure::LinkChanged),
                () = ready => {},
                () = self.clock.sleep_until(deadline) => {},
            }
        }
    }

    async fn try_end_live_launch(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        central_id: &CentralSessionId,
        current: Option<&RegisteredWorkLink>,
    ) -> bool {
        let mut store = self.store.lock().await;
        match store.provider_registration_state(target).await {
            Ok(Some(ProviderRegistrationState::Launched {
                attachment: saved, ..
            })) if &saved == attachment => {}
            // The duty only owns the original launched row.
            Ok(_) => return true,
            Err(_) => return false,
        }
        if self.exact_enrollment_ended(attachment)
            || current.is_some_and(|link| replacement_for(attachment, link))
        {
            return store
                .settle_provider_registration(
                    target,
                    attachment,
                    &ProviderSessionEnding::EnrollmentEnded {
                        central_session_id: central_id.clone(),
                    },
                    self.now_ms(),
                )
                .await
                .is_ok();
        }
        drop(store);
        if let Some(link) = current.filter(|link| attachment_uses_link(attachment, link)) {
            return self
                .end(
                    link,
                    target,
                    attachment,
                    EndSessionTarget::CentralId {
                        session_id: central_id.clone(),
                    },
                    RouterEndCause::GivenUp {},
                )
                .await
                .is_ok();
        }
        false
    }

    fn exact_enrollment_ended(&self, attachment: &ProviderRegistrationAttachment) -> bool {
        self.calls
            .ended_enrollment()
            .is_some_and(|ending| attachment_uses_enrollment(attachment, &ending))
    }
}
