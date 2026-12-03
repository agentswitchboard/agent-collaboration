//! Typed Central Register and End exchanges and the durable decision after a reply.

use super::{
    CALL_BUDGET, ProviderSessionRegistration, RegistrationFailure, attachment_uses_link,
    secret_context,
};
use central_link_protocol::session_lifecycle_rpc::{EndFleetSessionRpc, RegisterFleetSessionRpc};
use codex_router_secret_store::session_secret_sealer::{SessionSecret, SessionSecretSealer};
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, RegisterFleetSession,
    RegisterFleetSessionReply, RegisterMode, RouterEndCause, SessionCreator,
};
use switchboard_message_system::{
    CallNotReached, CentralWorkOutcome, CentralWorkRefusalStatus, RegisteredWorkLink,
};
use switchboard_session_store::{
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderRegistrationState,
    ProviderSessionBinding, ProviderSessionEnding,
};
use tokio_util::sync::CancellationToken;

pub(super) enum RegistrationAttempt<'run> {
    Initial(&'run CancellationToken),
    CrashRecovery,
}

impl ProviderSessionRegistration {
    pub(super) async fn register(
        &self,
        link: &RegisteredWorkLink,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        launch: ProviderRegistrationLaunch,
        creator: SessionCreator,
        attempt: RegistrationAttempt<'_>,
    ) -> Result<(), RegistrationFailure> {
        let initial = matches!(attempt, RegistrationAttempt::Initial(_));
        let agent_session_id: workspace_ids::SessionId = String::from(target.session_id.clone())
            .try_into()
            .map_err(|_| RegistrationFailure::UnsupportedProgram)?;
        let sealer = match SessionSecretSealer::load(&self.custody).await {
            Ok(sealer) => sealer,
            Err(_) => {
                if initial {
                    self.finish_unbound(target, attachment).await?;
                }
                return Err(RegistrationFailure::Store);
            }
        };
        let request = RegisterFleetSession {
            agent_session_id: agent_session_id.clone(),
            workspace_id: Some(attachment.workspace_id.clone()),
            agent_program: launch.agent_program,
            session_kind: launch.session_kind,
            creator,
            mode: if initial {
                RegisterMode::Initial {}
            } else {
                RegisterMode::CrashRecovery {}
            },
        };
        let mut sending_link = link.clone();
        let reply = loop {
            if let RegistrationAttempt::Initial(stopped) = attempt
                && stopped.is_cancelled()
            {
                return Err(RegistrationFailure::LinkChanged);
            }
            let outcome = self
                .calls
                .call_on::<RegisterFleetSessionRpc>(
                    &sending_link,
                    attachment.organization_id.clone(),
                    request.clone(),
                    self.clock.monotonic_now().after(CALL_BUDGET),
                )
                .await;
            match (&outcome, &attempt) {
                (CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame), _) => {
                    if initial {
                        self.finish_unbound(target, attachment).await?;
                    }
                    return Err(RegistrationFailure::UnsupportedProgram);
                }
                (
                    CentralWorkOutcome::NotReached(_) | CentralWorkOutcome::RefusedByLink(_),
                    RegistrationAttempt::Initial(stopped),
                ) => {
                    sending_link = self
                        .await_unsent_initial(&sending_link, attachment, target, stopped)
                        .await?;
                }
                _ => break outcome,
            }
        };
        let (central_id, secret) = match reply {
            CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
                central_session_id,
                address,
                secret,
            }) if address.machine_id == attachment.machine_id
                && address.session_id == agent_session_id =>
            {
                (central_session_id, secret)
            }
            CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered { .. })
            | CentralWorkOutcome::AnswerLost(_) => {
                if initial {
                    let _settled = self
                        .end_uncertain_start(&sending_link, target, attachment, agent_session_id)
                        .await;
                } else {
                    self.calls.request_retirement(&sending_link);
                }
                return Err(RegistrationFailure::PossiblySent);
            }
            CentralWorkOutcome::Answered(answer) => {
                self.finish_unbound(target, attachment).await?;
                return Err(match answer {
                    RegisterFleetSessionReply::AlreadyRegistered {} => {
                        RegistrationFailure::AlreadyRegistered
                    }
                    RegisterFleetSessionReply::AddressEnded {} => RegistrationFailure::AddressEnded,
                    RegisterFleetSessionReply::Refused { reason } => {
                        RegistrationFailure::Refused(reason)
                    }
                    _ => RegistrationFailure::Authority,
                });
            }
            CentralWorkOutcome::RefusedByCentral(_) => {
                self.finish_unbound(target, attachment).await?;
                return Err(RegistrationFailure::Authority);
            }
            CentralWorkOutcome::RefusedByLink(_) | CentralWorkOutcome::NotReached(_) => {
                return Err(RegistrationFailure::LinkChanged);
            }
        };
        let secret =
            SessionSecret::copy_from(secret.expose_secret()).ok_or(RegistrationFailure::Store)?;
        let context = secret_context(target, attachment, &central_id)?;
        let sealed = sealer
            .seal(&context, &secret)
            .map_err(|_| RegistrationFailure::Store)?;
        let binding = ProviderSessionBinding::new(central_id, sealed)
            .map_err(|_| RegistrationFailure::Store)?;
        let mut store = self.store.lock().await;
        if store
            .save_provider_registration(target, attachment, &binding, self.now_ms())
            .await
            .is_ok()
        {
            return Ok(());
        }
        let durable = store
            .reopen_registration_state(target)
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        if matches!(&durable, Some(ProviderRegistrationState::Registered { attachment: saved, binding: committed }) if saved == attachment && committed == &binding)
        {
            return Ok(());
        }
        if matches!(&durable, Some(ProviderRegistrationState::Launched { attachment: saved, .. }) if saved == attachment)
        {
            drop(store);
            let _settled = self
                .end(
                    &sending_link,
                    target,
                    attachment,
                    EndSessionTarget::CentralId {
                        session_id: binding.central_session_id,
                    },
                    RouterEndCause::GivenUp {},
                )
                .await;
        }
        Err(RegistrationFailure::Store)
    }

    async fn await_unsent_initial(
        &self,
        previous: &RegisteredWorkLink,
        attachment: &ProviderRegistrationAttachment,
        target: &SessionRef,
        stopped: &CancellationToken,
    ) -> Result<RegisteredWorkLink, RegistrationFailure> {
        loop {
            let ready = tokio::select! {
                biased;
                () = stopped.cancelled() => return Err(RegistrationFailure::LinkChanged),
                result = self.calls.next_registered_link(None) => result,
                () = self.clock.sleep_until(self.clock.monotonic_now().after(CALL_BUDGET)) => continue,
            };
            match ready {
                Some(Ok(link)) if &link != previous && attachment_uses_link(attachment, &link) => {
                    return Ok(link);
                }
                Some(Ok(link)) if attachment_uses_link(attachment, &link) => {
                    // An already ready carrier can have had a full or busy writer before any bytes crossed.
                    tokio::select! {
                        biased;
                        () = stopped.cancelled() => return Err(RegistrationFailure::LinkChanged),
                        () = self.clock.sleep_until(self.clock.monotonic_now().after(std::time::Duration::from_millis(100))) => return Ok(link),
                    }
                }
                Some(Ok(_)) => break,
                Some(Err(refusal))
                    if refusal.status == CentralWorkRefusalStatus::EnrollmentEnded =>
                {
                    break;
                }
                _ => return Err(RegistrationFailure::LinkChanged),
            }
        }
        self.finish_unbound(target, attachment).await?;
        Err(RegistrationFailure::LinkChanged)
    }

    pub(super) async fn end_uncertain_start(
        &self,
        originating_link: &RegisteredWorkLink,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        agent_session_id: workspace_ids::SessionId,
    ) -> Result<(), RegistrationFailure> {
        self.calls.request_retirement(originating_link);
        let replacement = router_clock::timeout(
            self.clock.as_ref(),
            CALL_BUDGET,
            self.calls.next_registered_link(Some(originating_link)),
        )
        .await
        .map_err(|_| RegistrationFailure::PossiblySent)?;
        match replacement {
            Some(Ok(link)) if attachment_uses_link(attachment, &link) => {
                self.end(
                    &link,
                    target,
                    attachment,
                    EndSessionTarget::Address { agent_session_id },
                    RouterEndCause::GivenUp {},
                )
                .await
            }
            Some(Ok(_)) => self.finish_unbound(target, attachment).await,
            Some(Err(refusal))
                if refusal.status
                    == switchboard_message_system::CentralWorkRefusalStatus::EnrollmentEnded =>
            {
                self.finish_unbound(target, attachment).await
            }
            _ => Err(RegistrationFailure::PossiblySent),
        }
    }

    pub(super) async fn end(
        &self,
        link: &RegisteredWorkLink,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        end_target: EndSessionTarget,
        cause: RouterEndCause,
    ) -> Result<(), RegistrationFailure> {
        if !attachment_uses_link(attachment, link) {
            return Err(RegistrationFailure::LinkChanged);
        }
        let by_address = matches!(&end_target, EndSessionTarget::Address { .. });
        let result = self
            .calls
            .call_on::<EndFleetSessionRpc>(
                link,
                attachment.organization_id.clone(),
                EndFleetSession {
                    target: end_target,
                    cause,
                },
                self.clock.monotonic_now().after(CALL_BUDGET),
            )
            .await;
        let ending = match result {
            CentralWorkOutcome::Answered(
                EndFleetSessionReply::Settled {
                    central_session_id,
                    settlement,
                    address,
                }
                | EndFleetSessionReply::AlreadySettled {
                    central_session_id,
                    settlement,
                    address,
                },
            ) if address.machine_id == attachment.machine_id
                && address.session_id.as_str() == String::from(target.session_id.clone()) =>
            {
                ProviderSessionEnding::Settled {
                    central_session_id,
                    settlement,
                }
            }
            CentralWorkOutcome::Answered(EndFleetSessionReply::NoSuchSession {}) if by_address => {
                ProviderSessionEnding::Unbound
            }
            _ => return Err(RegistrationFailure::PossiblySent),
        };
        self.store
            .lock()
            .await
            .settle_provider_registration(target, attachment, &ending, self.now_ms())
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        Ok(())
    }

    pub(super) async fn finish_unbound(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
    ) -> Result<(), RegistrationFailure> {
        self.store
            .lock()
            .await
            .settle_provider_registration(
                target,
                attachment,
                &ProviderSessionEnding::Unbound,
                self.now_ms(),
            )
            .await
            .map_err(|_| RegistrationFailure::Store)?;
        Ok(())
    }
}
