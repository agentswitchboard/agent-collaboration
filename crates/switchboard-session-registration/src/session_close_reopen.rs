//! Save an authorized session change at Central and mirror its answer before
//! the caller touches the harness. An uncertain write is safe to repeat.
use central_link_protocol::session_lifecycle_rpc::{CloseSessionRpc, ReopenSessionRpc};
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{
    AttachmentGeneration, CloseFleetSession, CloseFleetSessionReply, CloseSessionTarget,
    EndedSessionCause, PresentedSessionSecret, ReopenFleetSession, ReopenFleetSessionReply,
    ReopenSessionTarget, SessionCloseCaller, SessionSettlement,
};
use switchboard_credentials_store::{StoredCredentialState, StoredSessionCredential};
use switchboard_message_system::{CentralWorkOutcome, RegisteredWorkLink};
use switchboard_session_store_contracts::{
    ProviderRegistrationState, ProviderSessionEnding, SavedSessionCommand, SessionCommandRefusal,
    SessionDesiredState,
};
use workspace_ids::SessionId;

use crate::{
    CALL_BUDGET, ProviderSessionRegistration, credential_matches_binding,
    interactive_session_credentials::{
        credential_state, credential_uses_enrollment, stored_session_ref,
    },
};

use crate::session_control_contract::{
    SessionCloseReopenError, SessionCloseSaved, SessionControlCaller, SessionControlTarget,
    SessionReopenSaved, closed_state,
};
use SessionCloseReopenError as Failure;

pub(crate) fn agent_id(target: &SessionRef) -> Result<SessionId, Failure> {
    String::from(target.session_id.clone())
        .try_into()
        .map_err(|_| Failure::NoSuchSession)
}

pub(crate) fn refuse_unless_open(state: SessionDesiredState) -> Result<(), Failure> {
    state
        .authorize(SavedSessionCommand::Load)
        .map_err(|reason| match reason {
            SessionCommandRefusal::Closed => Failure::SessionClosed,
            SessionCommandRefusal::Archived => Failure::SessionArchived,
        })
}

fn answer<T>(outcome: CentralWorkOutcome<T>) -> Result<T, Failure> {
    match outcome {
        CentralWorkOutcome::Answered(reply) => Ok(reply),
        CentralWorkOutcome::AnswerLost(_) => Err(Failure::OutcomeUnknown),
        CentralWorkOutcome::RefusedByCentral(
            central_link_protocol::LinkCallRefusal::SessionProofNotAccepted
            | central_link_protocol::LinkCallRefusal::NotPermitted,
        ) => Err(Failure::NotAuthorized),
        CentralWorkOutcome::RefusedByCentral(_)
        | CentralWorkOutcome::RefusedByLink(_)
        | CentralWorkOutcome::NotReached(_) => Err(Failure::Unavailable),
    }
}

impl ProviderSessionRegistration {
    /// Scheduled runs arrive by the machine's agent session ID, before
    /// provider selection. A closed address cannot fall through to Codex.
    pub async fn session_desired_state_by_id(
        &self,
        id: &SessionId,
    ) -> Result<Option<SessionDesiredState>, Failure> {
        if let Some(state) = self
            .store
            .lock()
            .await
            .session_desired_state_by_id(id)
            .await
            .map_err(|_| Failure::Unavailable)?
        {
            return Ok(Some(state));
        }
        self.interactive_sessions()
            .session_desired_state_by_id(id)
            .await
            .map_err(|_| Failure::Unavailable)
    }

    pub async fn session_desired_state(
        &self,
        target: &SessionRef,
    ) -> Result<Option<SessionDesiredState>, Failure> {
        Ok(self
            .session_state_with_closures(target)
            .await?
            .map(|(state, _)| state))
    }

    /// Provider queue admission needs the closure count even after a reopen.
    pub async fn session_state_with_closures(
        &self,
        target: &SessionRef,
    ) -> Result<Option<(SessionDesiredState, u64)>, Failure> {
        let id = agent_id(target)?;
        let mut store = self.store.lock().await;
        if let Some((state, count)) = store
            .session_state_with_closures_by_id(&id)
            .await
            .map_err(|_| Failure::Unavailable)?
        {
            match store
                .provider_registration_state(target)
                .await
                .map_err(|_| Failure::Unavailable)?
            {
                Some(ProviderRegistrationState::Ended { .. })
                    if state != SessionDesiredState::Archived =>
                {
                    return Err(Failure::SessionEnded);
                }
                Some(ProviderRegistrationState::Launched { .. }) => {
                    return Err(Failure::Unavailable);
                }
                Some(_) => return Ok(Some((state, count))),
                None => return Err(Failure::NoSuchSession),
            }
        }
        drop(store);
        let Some(credential) = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&id)
            .await
            .map_err(|_| Failure::Unavailable)?
        else {
            return Ok(None);
        };
        if stored_session_ref(&credential).as_ref() != Some(target) {
            return Err(Failure::NoSuchSession);
        }
        // Without a provider session record there is no prompt queue to fence across a close.
        Ok(Some((credential_state(credential.desired_state), 0)))
    }

    /// An unknown local history may be loaded under the existing provider
    /// policy. A failed lookup never grants that exception.
    pub async fn require_open_session(&self, target: &SessionRef) -> Result<(), Failure> {
        if let Some(state) = self.session_desired_state(target).await? {
            refuse_unless_open(state)?;
        }
        self.ensure_header_if_registered(target).await;
        Ok(())
    }

    async fn control_caller(
        &self,
        link: &RegisteredWorkLink,
        caller: SessionControlCaller<'_>,
    ) -> Result<SessionCloseCaller, Failure> {
        let SessionControlCaller::Session(session) = caller else {
            return Ok(SessionCloseCaller::RouterOperator {});
        };
        // Checking a malformed caller proof must never end a registration.
        // The remote-create proof helper may issue a compensating End.
        let credential = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&agent_id(session)?)
            .await
            .map_err(|_| Failure::Unavailable)?
            .ok_or(Failure::NotAuthorized)?;
        if stored_session_ref(&credential).as_ref() != Some(session)
            || !credential_uses_enrollment(&credential, link.enrollment())
        {
            return Err(Failure::NotAuthorized);
        }
        let context = codex_router_secret_store::session_secret_sealer::SessionSecretContext::new(
            credential.machine_id.as_str(),
            &credential.enrollment_id,
            credential.agent_session_id.as_str(),
            credential.central_session_id.as_str(),
        )
        .map_err(|_| Failure::NotAuthorized)?;
        let secret = self
            .unseal_secret(&context, credential.sealed_secret())
            .await
            .map_err(|_| Failure::Unavailable)?;
        let current = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(&credential.central_session_id)
            .await
            .map_err(|_| Failure::Unavailable)?
            .ok_or(Failure::NotAuthorized)?;
        if current != credential {
            return Err(Failure::NotAuthorized);
        }
        let caller = self
            .control_target(link, current)
            .await
            .map_err(|_| Failure::NotAuthorized)?;
        if self.require_open_session(session).await.is_err() {
            return Err(Failure::NotAuthorized);
        }
        if self.registered_link().as_ref().ok() != Some(link) {
            return Err(Failure::Unavailable);
        }
        Ok(SessionCloseCaller::Session {
            session_id: caller.central_id,
            presented: PresentedSessionSecret::Secret { secret },
        })
    }

    pub(crate) async fn control_target(
        &self,
        link: &RegisteredWorkLink,
        credential: StoredSessionCredential,
    ) -> Result<SessionControlTarget, Failure> {
        if !credential_uses_enrollment(&credential, link.enrollment())
            || crate::InteractiveHarness::from_stored(credential.agent_program).endpoint_id()
                != credential.endpoint_id
        {
            return Err(Failure::NoSuchSession);
        }
        let session = stored_session_ref(&credential).ok_or(Failure::Unavailable)?;
        let mut store = self.store.lock().await;
        let attachment = match store
            .provider_registration_state(&session)
            .await
            .map_err(|_| Failure::Unavailable)?
        {
            Some(ProviderRegistrationState::Registered {
                attachment,
                binding,
            }) if credential_matches_binding(&credential, &session, &attachment, &binding) => {
                Some(attachment)
            }
            None if !store
                .has_any_provider_session_record(&credential.agent_session_id)
                .await
                .map_err(|_| Failure::Unavailable)? =>
            {
                None
            }
            Some(ProviderRegistrationState::Ended { .. }) => return Err(Failure::SessionEnded),
            _ => return Err(Failure::Unavailable),
        };
        Ok(SessionControlTarget {
            session,
            central_id: credential.central_session_id,
            address: workspace_ids::SessionRef {
                machine_id: credential.machine_id,
                session_id: credential.agent_session_id,
            },
            generation: AttachmentGeneration::try_from(credential.attachment_generation)
                .map_err(|_| Failure::Unavailable)?,
            attachment,
        })
    }

    async fn prepare_session_control(
        &self,
        target: &SessionRef,
        caller: SessionControlCaller<'_>,
    ) -> Result<(RegisteredWorkLink, SessionControlTarget, SessionCloseCaller), Failure> {
        if self.session_desired_state(target).await? == Some(SessionDesiredState::Archived) {
            return Err(Failure::SessionArchived);
        }
        let link = self.registered_link().map_err(|_| Failure::Unavailable)?;
        let credential = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_agent_session_id(&agent_id(target)?)
            .await
            .map_err(|_| Failure::Unavailable)?
            .ok_or(Failure::NoSuchSession)?;
        let binding = self.control_target(&link, credential).await?;
        if &binding.session != target {
            return Err(Failure::NoSuchSession);
        }
        let caller = self.control_caller(&link, caller).await?;
        Ok((link, binding, caller))
    }

    pub(crate) async fn mirror_session_state(
        &self,
        link: &RegisteredWorkLink,
        binding: &SessionControlTarget,
        state: SessionDesiredState,
    ) -> Result<(), Failure> {
        let mut sessions = self.store.lock().await;
        let mut credentials = self.credentials.lock().await;
        let current = credentials
            .lookup_session_credential_by_central_id(&binding.central_id)
            .await
            .map_err(|_| Failure::OutcomeUnknown)?
            .ok_or(Failure::OutcomeUnknown)?;
        if !credential_uses_enrollment(&current, link.enrollment())
            || current.attachment_generation != binding.generation.as_i64()
            || stored_session_ref(&current).as_ref() != Some(&binding.session)
            || self.registered_link().as_ref().ok() != Some(link)
        {
            return Err(Failure::OutcomeUnknown);
        }
        let saved = if let Some(attachment) = &binding.attachment {
            let Some(ProviderRegistrationState::Registered {
                attachment: fresh,
                binding: provider,
            }) = sessions
                .provider_registration_state(&binding.session)
                .await
                .map_err(|_| Failure::OutcomeUnknown)?
            else {
                return Err(Failure::OutcomeUnknown);
            };
            if &fresh != attachment
                || !credential_matches_binding(&current, &binding.session, &fresh, &provider)
            {
                return Err(Failure::OutcomeUnknown);
            }
            sessions
                .set_session_desired_state(&binding.session, state, self.now_ms())
                .await
                .map_err(|_| Failure::OutcomeUnknown)?
        } else {
            if sessions
                .has_any_provider_session_record(&binding.address.session_id)
                .await
                .map_err(|_| Failure::OutcomeUnknown)?
            {
                return Err(Failure::OutcomeUnknown);
            }
            let desired = match state {
                SessionDesiredState::Open => StoredCredentialState::Open,
                SessionDesiredState::Closed { closed_at_ms } => {
                    StoredCredentialState::Closed { closed_at_ms }
                }
                SessionDesiredState::Archived => StoredCredentialState::Archived,
            };
            credentials
                .set_session_desired_state(
                    &binding.central_id,
                    binding.generation.as_i64(),
                    desired,
                    self.now_ms(),
                )
                .await
                .map_err(|_| Failure::OutcomeUnknown)?
        };
        drop(credentials);
        drop(sessions);
        if !saved {
            return Err(Failure::OutcomeUnknown);
        }
        Ok(())
    }

    pub(crate) async fn mirror_control_ending(
        &self,
        link: &RegisteredWorkLink,
        target: &SessionControlTarget,
        settlement: SessionSettlement,
    ) -> Result<Failure, Failure> {
        let archived = matches!(
            &settlement,
            SessionSettlement::Ended {
                cause: EndedSessionCause::EndedForGood {},
                ..
            }
        );
        if let Some(attachment) = &target.attachment {
            let ending = ProviderSessionEnding::Settled {
                central_session_id: target.central_id.clone(),
                settlement: crate::calls::stored_settlement(settlement)
                    .map_err(|_| Failure::OutcomeUnknown)?,
            };
            if self.registered_link().as_ref().ok() != Some(link)
                || !self
                    .settle_central_ending(&target.session, attachment, &ending)
                    .await
                    .map_err(|_| Failure::OutcomeUnknown)?
            {
                return Err(Failure::OutcomeUnknown);
            }
        } else if archived {
            self.mirror_session_state(link, target, SessionDesiredState::Archived)
                .await?;
        }
        Ok(if archived {
            Failure::SessionArchived
        } else {
            Failure::SessionEnded
        })
    }

    pub async fn close_registered_session(
        &self,
        target: &SessionRef,
        caller: SessionControlCaller<'_>,
    ) -> Result<SessionCloseSaved, Failure> {
        let _lease = self.session_controls.explicit(target).await;
        let (link, binding, caller) = self.prepare_session_control(target, caller).await?;
        let request = CloseFleetSession {
            caller,
            target: CloseSessionTarget::CentralId {
                session_id: binding.central_id.clone(),
                attachment_generation: binding.generation,
            },
        };
        let reply = answer(
            self.calls
                .call_on::<CloseSessionRpc>(
                    &link,
                    link.enrollment().organization_id.clone(),
                    request,
                    self.clock.monotonic_now().after(CALL_BUDGET),
                )
                .await,
        )?;
        binding.matches_reply(reply.target())?;
        let (saved, time) = match reply {
            CloseFleetSessionReply::Closed { closed_at, .. } => {
                (SessionCloseSaved::Closed, closed_at)
            }
            CloseFleetSessionReply::AlreadyClosed { closed_at, .. } => {
                (SessionCloseSaved::AlreadyClosed, closed_at)
            }
            CloseFleetSessionReply::AlreadyEnded { settlement, .. } => {
                return Err(self
                    .mirror_control_ending(&link, &binding, settlement)
                    .await?);
            }
            CloseFleetSessionReply::NotAuthorized {} => return Err(Failure::NotAuthorized),
            CloseFleetSessionReply::NoSuchSession {} => return Err(Failure::NoSuchSession),
        };
        #[cfg(any(test, feature = "test-support"))]
        self.before_close_mirror.reached().await;
        self.mirror_session_state(&link, &binding, closed_state(&time)?)
            .await?;
        self.session_controls.committed(target);
        self.calls
            .stop_waiting_notices_for_closed_session(&binding.address)
            .await
            .map_err(|_| Failure::OutcomeUnknown)?;
        Ok(saved)
    }

    pub async fn reopen_registered_session(
        &self,
        target: &SessionRef,
        caller: SessionControlCaller<'_>,
    ) -> Result<SessionReopenSaved, Failure> {
        let _lease = self.session_controls.explicit(target).await;
        let (link, binding, caller) = self.prepare_session_control(target, caller).await?;
        let request = ReopenFleetSession {
            caller,
            target: ReopenSessionTarget::CentralId {
                session_id: binding.central_id.clone(),
                attachment_generation: binding.generation,
            },
        };
        let reply = answer(
            self.calls
                .call_on::<ReopenSessionRpc>(
                    &link,
                    link.enrollment().organization_id.clone(),
                    request,
                    self.clock.monotonic_now().after(CALL_BUDGET),
                )
                .await,
        )?;
        binding.matches_reply(reply.target())?;
        let saved = match reply {
            ReopenFleetSessionReply::Reopened { .. } => SessionReopenSaved::Reopened,
            ReopenFleetSessionReply::AlreadyOpen { .. } => SessionReopenSaved::AlreadyOpen,
            ReopenFleetSessionReply::SessionEnded { settlement, .. } => {
                return Err(self
                    .mirror_control_ending(&link, &binding, settlement)
                    .await?);
            }
            ReopenFleetSessionReply::NotAuthorized {} => return Err(Failure::NotAuthorized),
            ReopenFleetSessionReply::NoSuchSession {} => return Err(Failure::NoSuchSession),
        };
        self.mirror_session_state(&link, &binding, SessionDesiredState::Open)
            .await?;
        self.ensure_header_if_registered(target).await;
        self.session_controls.committed(target);
        Ok(saved)
    }
}

#[cfg(test)]
#[path = "session_close_reopen_test.rs"]
mod tests;
