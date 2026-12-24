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
            registration
                .archive_session(&target, generation)
                .await
                .map(|ending| match ending {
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
                .map_err(|_| CentralRefused("archive not settled".into()))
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

    fn register_forked_session<'call>(
        &'call self,
        child: &'call ForkedChild,
    ) -> PortCall<'call, Result<CentralSessionId, CentralRefused>> {
        Box::pin(async move {
            let Some((target, attachment, id)) = self
                .store
                .lookup_registered_scope(&child.child_session_id)
                .await
                .ok()
                .flatten()
            else {
                return Err(CentralRefused("child registration unavailable".into()));
            };
            if Some(target) != provider_session(&child.child)
                || Some(&attachment.workspace_id) != child.workspace_id.as_ref()
            {
                return Err(CentralRefused("child binding changed".into()));
            }
            Ok(id)
        })
    }
}
