//! Route creation effects before and after adoption.
use super::{
    AcceptedRunSettings, ActivationSetup, CreateAttempt, CreatePreparation, CreateProgress,
    CreatedSettingsFailure, OwnerAddress, OwnerCallerWakes, OwnerCompletionPort,
    OwnerCreateFailure, OwnerEffect, OwnerEvent, OwnerTaskError, ProvisionalCreate, RemoteEffect,
    SessionOwnerPorts, SessionWireRequest, save, take,
};
use provider_session_machines::{
    session_lifecycle_machine::LoadAttempt, session_owner::RunAttempt,
};

impl SessionOwnerPorts for ProvisionalCreate {
    fn silent_restore_message(
        &self,
        owner: OwnerAddress,
        run: RunAttempt<LoadAttempt>,
    ) -> Option<&'static str> {
        self.adopted.as_ref()?.silent_restore_message(owner, run)
    }

    fn execute_dispatch_mark(
        &mut self,
        address: OwnerAddress,
        mark: provider_session_machines::session_owner::TurnDispatchMark,
        deadline: router_clock::ClockInstant,
        completions: &OwnerCompletionPort,
        caller_wakes: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        self.adopted
            .as_mut()
            .ok_or(OwnerTaskError::ExecutorStopped)?
            .execute_dispatch_mark(address, mark, deadline, completions, caller_wakes)
    }

    fn execute(
        &mut self,
        address: OwnerAddress,
        effect: OwnerEffect,
        completions: &OwnerCompletionPort,
        caller_wakes: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        match effect {
            OwnerEffect::Wire(SessionWireRequest::Create { operation }) => {
                self.start(address, operation, completions)
            }
            OwnerEffect::AdoptProviderId {
                operation,
                provider_id,
            } => self.adopt(address, operation, provider_id, completions, caller_wakes),
            OwnerEffect::CreateSettled { outcome, .. } => {
                self.reply(address, outcome, caller_wakes);
                Ok(None)
            }
            OwnerEffect::Publish(batch) if self.adopted.is_none() => {
                self.rebase = Some(batch);
                Ok(None)
            }
            OwnerEffect::ActivateCreated {
                operation,
                generation,
                facts,
            } => {
                let ports = self
                    .adopted
                    .as_mut()
                    .ok_or(OwnerTaskError::ExecutorStopped)?;
                let Some(Ok(CreatePreparation::Configured(settings))) = take(&self.prepared) else {
                    return Err(OwnerTaskError::ExecutorStopped);
                };
                let setup = ActivationSetup::Created {
                    attempt: CreateAttempt(operation),
                    generation,
                };
                let accepted = AcceptedRunSettings {
                    catalogue: facts.catalogue.as_ref().clone().into_record(),
                    router_auto_requested: facts.router_auto_requested,
                };
                // Registration saved the row before configuration. Offer its selection on the
                // same FIFO before activation can let a later user setting overtake it.
                if let Some(request) = self.registered_selection.take() {
                    let (model, effort) = settings
                        .confirmed_selection(request.model.is_some(), request.effort.is_some());
                    if model.is_some() || effort.is_some() {
                        match ports.save_creation_selection(address, model, effort) {
                            Ok(ticket) => self.selection_write = Some(ticket),
                            Err(error) => {
                                tracing::warn!(%error, "could not enqueue the initial model and effort save")
                            }
                        }
                    }
                }
                let progress = match ports.activate(setup, accepted) {
                    Ok(()) => {
                        let retains_live_session = settings
                            .settings_failure
                            .as_ref()
                            .is_none_or(CreatedSettingsFailure::retains_live_session);
                        if let Some(pending) = self.mcp_token_custody.take()
                            && retains_live_session
                        {
                            ports.bind_created_token(pending, generation.number());
                        }
                        self.settings = Some(*settings);
                        CreateProgress::Activated { operation, facts }
                    }
                    Err(reason) => {
                        drop(self.mcp_token_custody.take());
                        save(
                            &self.prepared,
                            Some(Err(OwnerCreateFailure::Activation {
                                reason,
                                session: settings.session,
                                permission_mode: settings.permission_mode,
                            })),
                        );
                        CreateProgress::Failed {
                            operation,
                            remote: RemoteEffect::Applied,
                        }
                    }
                };
                Ok(Some(OwnerEvent::Create(progress)))
            }
            other => self
                .adopted
                .as_mut()
                .ok_or(OwnerTaskError::ExecutorStopped)?
                .execute(address, other, completions, caller_wakes),
        }
    }
}
