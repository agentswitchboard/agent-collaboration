//! Typed Central Register and End exchanges and the durable decision after a reply.

use super::{
    CALL_BUDGET, LIVE_REGISTRATION_RETRY, ProviderSessionRegistration, RegistrationFailure,
    attachment_uses_link,
    registration_state::{
        RegisterFailure, RegistrationAttempt, RegistrationEndDuty, SaveDisposition,
        save_disposition,
    },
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
use switchboard_credentials_store::{SessionCredentialWrite, StoredCredentialHarness};
use switchboard_message_system::{
    CallNotReached, CentralWorkOutcome, CentralWorkRefusalStatus, RegisteredWorkLink,
};
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderSessionBinding,
    ProviderSessionEnding, StoredEndCause, StoredHarness, StoredSessionKind,
    StoredSessionSettlement,
};
use tokio_util::sync::CancellationToken;

impl ProviderSessionRegistration {
    pub(super) async fn register(
        &self,
        link: &RegisteredWorkLink,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        launch: ProviderRegistrationLaunch,
        creator: SessionCreator,
        attempt: RegistrationAttempt<'_>,
    ) -> Result<workspace_ids::CentralSessionId, RegisterFailure> {
        let initial = matches!(attempt, RegistrationAttempt::Initial(..));
        let working_folder = match attempt {
            // A directory containing control characters is still a valid local
            // path. Leave its display label absent instead of refusing launch.
            RegistrationAttempt::Initial(_, cwd) => String::from(cwd.clone()).try_into().ok(),
            RegistrationAttempt::CrashRecovery => None,
        };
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
                StoredHarness::Antigravity => HarnessKind::Antigravity,
            },
            session_kind: match launch.session_kind {
                StoredSessionKind::Ordinary {} => SessionKind::Ordinary {},
                StoredSessionKind::Delegate { parent } => SessionKind::Delegate { parent },
            },
            creator,
            mode: if self
                .store
                .lock()
                .await
                .side_session(target)
                .await
                .map_err(|_| RegistrationFailure::Store)?
                .is_some_and(|s| {
                    !matches!(
                        s.lifetime,
                        switchboard_session_store::side_session_records::LeaseLifetime::Kept
                    )
                }) {
                RegisterMode::Ephemeral { recovery: !initial }
            } else if initial {
                RegisterMode::Initial {}
            } else {
                RegisterMode::CrashRecovery {}
            },
            title: None,
            working_folder,
            summary: None,
        };
        let mut sending_link = link.clone();
        let reply = loop {
            if let RegistrationAttempt::Initial(stopped, _) = attempt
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
                    RegistrationAttempt::Initial(stopped, _),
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
                self.calls.request_retirement(&sending_link);
                return Err(RegisterFailure::EndPending(
                    RegistrationEndDuty::PossiblyWritten {
                        originating_link: sending_link,
                        agent_session_id,
                    },
                ));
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
        // Shutdown while Central was deciding can leave an uncommitted binding.
        if matches!(attempt,RegistrationAttempt::Initial(token, _) if token.is_cancelled()) {
            return Err(RegisterFailure::EndPending(
                RegistrationEndDuty::UncommittedBinding(central_id),
            ));
        }
        let sealed = secret_context(target, attachment, &central_id)
            .ok()
            .zip(SessionSecret::copy_from(secret.expose_secret()))
            .and_then(|(context, secret)| sealer.seal(&context, &secret).ok());
        let credential_write = sealed.and_then(|sealed| {
            SessionCredentialWrite::new(
                central_id.clone(),
                attachment.machine_id.clone(),
                attachment.organization_id.as_str().to_owned(),
                attachment.enrollment_id.as_str().to_owned(),
                attachment.workspace_id.clone(),
                match launch.agent_program {
                    StoredHarness::Codex => StoredCredentialHarness::Codex,
                    StoredHarness::Claude => StoredCredentialHarness::Claude,
                    StoredHarness::Cursor => StoredCredentialHarness::Cursor,
                    StoredHarness::Antigravity => StoredCredentialHarness::Antigravity,
                },
                String::from(target.endpoint.service_id.clone()),
                String::from(target.endpoint.endpoint_id.clone()),
                agent_session_id.clone(),
                sealed,
            )
            .ok()
        });
        let Some(credential_write) = credential_write else {
            return Err(RegisterFailure::EndPending(
                RegistrationEndDuty::UncommittedBinding(central_id),
            ));
        };
        let binding = ProviderSessionBinding::new(central_id.clone());
        let now_ms = self.now_ms();
        {
            let mut credentials = self.credentials.lock().await;
            let saved = if initial {
                credentials
                    .save_session_credential(&credential_write, now_ms)
                    .await
            } else {
                credentials
                    .replace_unconfirmed_recovery_credential(&credential_write, now_ms)
                    .await
                    .map(|_| ())
            };
            if saved.is_err() {
                match credentials
                    .reopen_session_credential_by_central_id(&central_id)
                    .await
                {
                    Ok(Some(saved))
                        if saved.sealed_secret() == credential_write.sealed_secret() => {}
                    Ok(_) => {
                        return Err(RegisterFailure::EndPending(
                            RegistrationEndDuty::UncommittedBinding(central_id),
                        ));
                    }
                    Err(_) => return Err(RegisterFailure::VerifySaved(binding)),
                }
            }
        }
        let mut store = self.store.lock().await;
        if matches!(attempt,RegistrationAttempt::Initial(token, _) if token.is_cancelled()) {
            drop(store);
            self.delete_credential_for(target, Some(&central_id)).await;
            return Err(RegisterFailure::EndPending(
                RegistrationEndDuty::UncommittedBinding(central_id),
            ));
        }
        if store
            .save_provider_registration(target, attachment, &binding, now_ms)
            .await
            .is_ok()
        {
            self.local_records
                .record_registered(target, attachment, &binding.central_session_id);
            drop(store);
            self.ensure_session_header(target, attachment, &central_id)
                .await;
            return Ok(central_id);
        }
        match store.reopen_registration_state(target).await {
            Ok(state) => match save_disposition(state, attachment, &binding) {
                SaveDisposition::Committed => {
                    self.local_records.record_registered(
                        target,
                        attachment,
                        &binding.central_session_id,
                    );
                    drop(store);
                    self.ensure_session_header(target, attachment, &central_id)
                        .await;
                    return Ok(central_id);
                }
                SaveDisposition::Other => {
                    drop(store);
                    self.delete_credential_for(target, Some(&central_id)).await;
                }
                SaveDisposition::Launched if initial => {
                    drop(store);
                    self.delete_credential_for(target, Some(&central_id)).await;
                    return Err(RegisterFailure::EndPending(
                        RegistrationEndDuty::UncommittedBinding(central_id),
                    ));
                }
                SaveDisposition::Launched => {
                    drop(store);
                    self.delete_credential_for(target, Some(&central_id)).await;
                    let settled = self
                        .end(
                            &sending_link,
                            target,
                            attachment,
                            EndSessionTarget::CentralId {
                                session_id: central_id.clone(),
                                attachment_generation:
                                    fleet_identity_protocol::AttachmentGeneration::INITIAL,
                            },
                            RouterEndCause::GivenUp {},
                        )
                        .await;
                    if settled.is_err() {
                        return Err(RegisterFailure::EndPending(
                            RegistrationEndDuty::UncommittedBinding(central_id),
                        ));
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
                        () = self.clock.sleep_until(self.clock.monotonic_now().after(LIVE_REGISTRATION_RETRY)) => return Ok(link),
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
            Some(Ok(link)) if attachment_uses_link(attachment, &link) => self
                .end(
                    &link,
                    target,
                    attachment,
                    EndSessionTarget::Address { agent_session_id },
                    RouterEndCause::GivenUp {},
                )
                .await
                .map(|_| ()),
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

    pub async fn archive_session(
        &self,
        target: &SessionRef,
        expected: workspace_ids::AttachmentGeneration,
    ) -> Result<ProviderSessionEnding, RegistrationFailure> {
        use switchboard_session_store_contracts::ProviderRegistrationState;
        #[cfg(any(test, feature = "test-support"))]
        self.before_archive.reached().await;
        if self.private_side(target).await? {
            return Err(RegistrationFailure::Authority);
        }
        let _lease = self.session_controls.explicit(target).await;
        let link = self
            .registered_link()
            .map_err(|_| RegistrationFailure::LinkChanged)?;
        let Some(ProviderRegistrationState::Registered {
            attachment,
            binding,
        }) = self
            .store
            .lock()
            .await
            .provider_registration_state(target)
            .await
            .map_err(|_| RegistrationFailure::Store)?
        else {
            return Err(RegistrationFailure::Authority);
        };
        let credential = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(&binding.central_session_id)
            .await
            .map_err(|_| RegistrationFailure::Store)?
            .ok_or(RegistrationFailure::Authority)?;
        if !super::credential_matches_binding(&credential, target, &attachment, &binding)
            || u64::try_from(credential.attachment_generation).ok() != Some(expected.get())
        {
            return Err(RegistrationFailure::Authority);
        }
        self.end(
            &link,
            target,
            &attachment,
            EndSessionTarget::CentralId {
                session_id: binding.central_session_id,
                attachment_generation: expected,
            },
            RouterEndCause::EndedForGood {},
        )
        .await
    }

    pub(super) async fn end(
        &self,
        link: &RegisteredWorkLink,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        end_target: EndSessionTarget,
        cause: RouterEndCause,
    ) -> Result<ProviderSessionEnding, RegistrationFailure> {
        let ending = self
            .request_end(link, target, attachment, end_target, cause)
            .await?;
        self.settle_central_ending(target, attachment, &ending)
            .await?;
        Ok(ending)
    }

    pub(super) async fn request_end(
        &self,
        link: &RegisteredWorkLink,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
        end_target: EndSessionTarget,
        cause: RouterEndCause,
    ) -> Result<ProviderSessionEnding, RegistrationFailure> {
        if !attachment_uses_link(attachment, link) {
            return Err(RegistrationFailure::LinkChanged);
        }
        let expected_id = match &end_target {
            EndSessionTarget::CentralId { session_id, .. } => Some(session_id.clone()),
            EndSessionTarget::Address { .. } => None,
        };
        #[cfg(any(test, feature = "test-support"))]
        self.end_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
        #[cfg(any(test, feature = "test-support"))]
        self.before_end_delivery.reached().await;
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
                if expected_id
                    .as_ref()
                    .is_some_and(|expected| expected != &central_session_id)
                {
                    return Err(RegistrationFailure::Authority);
                }
                ProviderSessionEnding::Settled {
                    central_session_id,
                    settlement: stored_settlement(settlement)?,
                }
            }
            CentralWorkOutcome::Answered(EndFleetSessionReply::NoSuchSession {})
                if expected_id.is_none() =>
            {
                ProviderSessionEnding::Unbound
            }
            _ => return Err(RegistrationFailure::PossiblySent),
        };
        Ok(ending)
    }

    pub(super) async fn finish_unbound(
        &self,
        target: &SessionRef,
        attachment: &ProviderRegistrationAttachment,
    ) -> Result<(), RegistrationFailure> {
        self.delete_credential_for(target, None).await;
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
        self.forget_registration(target);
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
