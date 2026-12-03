//! Typed Central Register and End exchanges and the durable decision after a reply.

use super::{
    CALL_BUDGET, ProviderSessionRegistration, RegistrationFailure, attachment_uses_link,
    secret_context,
};
use central_link_protocol::session_lifecycle_rpc::{EndFleetSessionRpc, RegisterFleetSessionRpc};
use codex_router_secret_store::{
    model::SecretStoreError,
    session_secret_sealer::{SessionSecret, SessionSecretSealer},
};
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, EndedSessionCause, HarnessKind,
    RegisterFleetSession, RegisterFleetSessionReply, RegisterMode, RouterEndCause, SessionCreator,
    SessionKind, SessionSettlement,
};
use switchboard_message_system::{
    CallNotReached, CentralWorkOutcome, CentralWorkRefusalStatus, RegisteredWorkLink,
};
use switchboard_session_store::{
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderRegistrationState,
    ProviderSessionBinding, ProviderSessionEnding, StoredEndCause, StoredHarness,
    StoredSessionKind, StoredSessionSettlement,
};
use tokio_util::sync::CancellationToken;

pub(super) enum RegistrationAttempt<'run> {
    Initial(&'run CancellationToken),
    CrashRecovery,
}

pub(super) enum RegisterFailure {
    Refused(RegistrationFailure),
    KeyUnavailableBeforeSend,
    VerifySaved(ProviderSessionBinding),
    EndUncommitted(workspace_ids::CentralSessionId),
}

impl From<RegistrationFailure> for RegisterFailure {
    fn from(failure: RegistrationFailure) -> Self {
        Self::Refused(failure)
    }
}

impl RegisterFailure {
    pub(super) fn into_start_failure(self) -> RegistrationFailure {
        match self {
            Self::Refused(failure) => failure,
            Self::KeyUnavailableBeforeSend | Self::VerifySaved(_) | Self::EndUncommitted(_) => {
                RegistrationFailure::Store
            }
        }
    }
}

pub(super) enum SaveDisposition {
    Committed,
    Launched,
    Other,
}

pub(super) fn save_disposition(
    state: Option<ProviderRegistrationState>,
    attachment: &ProviderRegistrationAttachment,
    expected: &ProviderSessionBinding,
) -> SaveDisposition {
    match state {
        Some(ProviderRegistrationState::Registered {
            attachment: saved,
            binding,
        }) if &saved == attachment && &binding == expected => SaveDisposition::Committed,
        Some(ProviderRegistrationState::Launched {
            attachment: saved, ..
        }) if &saved == attachment => SaveDisposition::Launched,
        _ => SaveDisposition::Other,
    }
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
    ) -> Result<(), RegisterFailure> {
        let initial = matches!(attempt, RegistrationAttempt::Initial(_));
        let agent_session_id: workspace_ids::SessionId = String::from(target.session_id.clone())
            .try_into()
            .map_err(|_| RegistrationFailure::UnsupportedProgram)?;
        let sealer = match SessionSecretSealer::load(&self.custody).await {
            Ok(sealer) => sealer,
            Err(SecretStoreError::KeyUnavailable) if !initial => {
                return Err(RegisterFailure::KeyUnavailableBeforeSend);
            }
            Err(_) => {
                if initial {
                    self.finish_unbound(target, attachment).await?;
                }
                return Err(RegistrationFailure::Store.into());
            }
        };
        let request = RegisterFleetSession {
            agent_session_id: agent_session_id.clone(),
            workspace_id: Some(attachment.workspace_id.clone()),
            agent_program: match launch.agent_program {
                StoredHarness::Codex => HarnessKind::Codex,
                StoredHarness::Claude => HarnessKind::Claude,
                StoredHarness::Cursor => HarnessKind::Cursor,
            },
            session_kind: match launch.session_kind {
                StoredSessionKind::Ordinary {} => SessionKind::Ordinary {},
                StoredSessionKind::Delegate { parent } => SessionKind::Delegate { parent },
            },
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
                return Err(RegistrationFailure::LinkChanged.into());
            }
            let outcome = self
                .calls
                .call_on::<RegisterFleetSessionRpc>(
                    &sending_link,
                    sending_link.enrollment().organization_id.clone(),
                    request.clone(),
                    self.clock.monotonic_now().after(CALL_BUDGET),
                )
                .await;
            match (&outcome, &attempt) {
                (CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame), _) => {
                    if initial {
                        self.finish_unbound(target, attachment).await?;
                    }
                    return Err(RegistrationFailure::UnsupportedProgram.into());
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
                return Err(RegistrationFailure::PossiblySent.into());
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
                }
                .into());
            }
            CentralWorkOutcome::RefusedByCentral(_) => {
                self.finish_unbound(target, attachment).await?;
                return Err(RegistrationFailure::Authority.into());
            }
            CentralWorkOutcome::RefusedByLink(_) | CentralWorkOutcome::NotReached(_) => {
                return Err(RegistrationFailure::LinkChanged.into());
            }
        };
        let binding = secret_context(target, attachment, &central_id)
            .ok()
            .zip(SessionSecret::copy_from(secret.expose_secret()))
            .and_then(|(context, secret)| sealer.seal(&context, &secret).ok())
            .and_then(|sealed| ProviderSessionBinding::new(central_id.clone(), sealed).ok());
        let Some(binding) = binding else {
            return Err(RegisterFailure::EndUncommitted(central_id));
        };
        let mut store = self.store.lock().await;
        if store
            .save_provider_registration(target, attachment, &binding, self.now_ms())
            .await
            .is_ok()
        {
            return Ok(());
        }
        match store.reopen_registration_state(target).await {
            Ok(state) => match save_disposition(state, attachment, &binding) {
                SaveDisposition::Committed => return Ok(()),
                SaveDisposition::Other => {}
                SaveDisposition::Launched => {
                    drop(store);
                    let settled = self
                        .end(
                            &sending_link,
                            target,
                            attachment,
                            EndSessionTarget::CentralId {
                                session_id: central_id.clone(),
                            },
                            RouterEndCause::GivenUp {},
                        )
                        .await;
                    if settled.is_err() {
                        return Err(RegisterFailure::EndUncommitted(central_id));
                    }
                }
            },
            Err(_) => return Err(RegisterFailure::VerifySaved(binding)),
        }
        Err(RegistrationFailure::Store.into())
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
                link.enrollment().organization_id.clone(),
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
                    settlement: stored_settlement(settlement)?,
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

pub(super) fn stored_settlement(
    settlement: SessionSettlement,
) -> Result<StoredSessionSettlement, RegistrationFailure> {
    let SessionSettlement::Ended { cause, time } = settlement;
    Ok(StoredSessionSettlement::Ended {
        cause: match cause {
            EndedSessionCause::EndedForGood {} => StoredEndCause::EndedForGood {},
            EndedSessionCause::GivenUp {} => StoredEndCause::GivenUp {},
            EndedSessionCause::Revoked {} => StoredEndCause::Revoked {},
            EndedSessionCause::MachineRevoked {} => StoredEndCause::MachineRevoked {},
        },
        time: String::from(time)
            .try_into()
            .map_err(|_| RegistrationFailure::Store)?,
    })
}
