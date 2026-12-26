//! Maps Central's settled cause to the command owner's archive outcome.
use super::{HostSessionCommandAdapter, PortCall, SessionLogKey, provider_session};
use switchboard_session_command_service::{
    ArchiveOutcome, CentralRefused, CentralSessionCommandPort, ForkedChild,
};
use switchboard_session_store_contracts::{
    ProviderSessionEnding, StoredEndCause, StoredSessionSettlement,
};
use workspace_ids::CentralSessionId;

impl CentralSessionCommandPort for HostSessionCommandAdapter {
    fn end_session<'a>(
        &'a self,
        session: &'a SessionLogKey,
        generation: workspace_ids::AttachmentGeneration,
    ) -> PortCall<'a, Result<ArchiveOutcome, CentralRefused>> {
        Box::pin(async move {
            let target = provider_session(session)
                .ok_or_else(|| CentralRefused("invalid session".into()))?;
            let slot = self.supervisor.registration_slot();
            let registration = slot
                .get()
                .ok_or_else(|| CentralRefused("registration unavailable".into()))?;
            let ending = registration
                .archive_session(&target, generation)
                .await
                .map_err(|_| CentralRefused("archive not settled".into()))?;
            self.supervisor.retirement_callback()(target).await;
            Ok(match ending {
                ProviderSessionEnding::Settled {
                    settlement:
                        StoredSessionSettlement::Ended {
                            cause: StoredEndCause::EndedForGood {},
                            ..
                        },
                    ..
                } => ArchiveOutcome::Archived,
                _ => ArchiveOutcome::EndedElsewhere,
            })
        })
    }

    fn publish_title<'call>(
        &'call self,
        session: &'call SessionLogKey,
        title: &'call str,
    ) -> PortCall<'call, Result<(), CentralRefused>> {
        Box::pin(async move {
            let target = provider_session(session)
                .ok_or_else(|| CentralRefused("not a provider session".to_owned()))?;
            self.supervisor
                .publish_router_title(&target, title)
                .await
                .map_err(CentralRefused)
        })
    }

    fn fork_binding<'call>(
        &'call self,
        child: &'call ForkedChild,
    ) -> PortCall<'call, Result<Option<CentralSessionId>, CentralRefused>> {
        Box::pin(async move {
            let Some(target) = provider_session(&child.child) else {
                return Ok(None);
            };
            // Read the durable binding directly. A link outage can temporarily
            // exclude a registered child from the live read directory.
            let state = self
                .restore_store
                .lock()
                .await
                .provider_registration_state(&target)
                .await
                .map_err(|_| CentralRefused("child binding unreadable".into()))?;
            match state {
                Some(
                    switchboard_session_store_contracts::ProviderRegistrationState::Registered {
                        attachment,
                        binding,
                    },
                ) if child.workspace_id.as_ref() == Some(&attachment.workspace_id) => {
                    Ok(Some(binding.central_session_id))
                }
                _ => Ok(None),
            }
        })
    }
}
