use super::{
    CommandRefusalCode, ForkOutcome, HostSessionCommandAdapter, ItemId, SessionLogKey,
    provider_session,
};
use switchboard_harness_controller::external_provider_supervisor::harness_connection::ForkReply;
use switchboard_harness_controller::session_authority::RegistrationDisposition;
pub(super) fn resolve_cut(supported: bool, id: Option<String>) -> Result<String, ForkOutcome> {
    if !supported {
        return Err(ForkOutcome::Unsupported);
    }
    id.ok_or(ForkOutcome::Refused(CommandRefusalCode::ForkRefused))
}
impl HostSessionCommandAdapter {
    pub(super) async fn dispatch_fork(
        &self,
        person: &workspace_ids::PersonId,
        session: &SessionLogKey,
        cut: Option<&ItemId>,
    ) -> ForkOutcome {
        if self.owner_person.as_ref() != Some(person) {
            return ForkOutcome::Unsupported;
        }
        let Some(target) = provider_session(session) else {
            return ForkOutcome::Unsupported;
        };
        let cut_message_id = if let Some(item) = cut {
            let supported = self.supervisor.supports_cut_fork(&target.endpoint);
            let message = if supported {
                match switchboard_session_events::hub_session_for_log_key(session) {
                    Some(board) => self.hub.fork_message_id(board, item).await,
                    None => None,
                }
            } else {
                None
            };
            match resolve_cut(supported, message) {
                Ok(id) => Some(id),
                Err(reason) => return reason,
            }
        } else {
            None
        };
        let unavailable = |cause: &'static str| {
            tracing::warn!(cause, "fork unavailable before agent dispatch");
            ForkOutcome::Refused(CommandRefusalCode::ForkUnavailable)
        };
        let record = match self.store.session_record(&target).await {
            Ok(Some(record)) => record,
            Ok(None) => return ForkOutcome::Refused(CommandRefusalCode::ForkRefused),
            Err(_) => return unavailable("parent record unreadable"),
        };
        let Some(record) = self.supervisor.bounded_fork_record(record) else {
            return unavailable("parent has no bounded fork setup");
        };
        let slot = self.supervisor.registration_slot();
        let Some(registrar) = slot.get() else {
            return unavailable("session registrar unavailable");
        };
        let registration = match registrar.prepare_owner_fork(&record).await {
            Ok(opening) => opening,
            Err(failure) => {
                let failure = crate::session_authority_adapters::project_failure(failure, false);
                if failure.disposition == RegistrationDisposition::CentralRefused {
                    tracing::warn!(cause = failure.message, "Central refused fork eligibility");
                    return ForkOutcome::Refused(CommandRefusalCode::ForkRefused);
                }
                return unavailable(failure.message);
            }
        };
        match self
            .supervisor
            .fork_provider_session(
                record,
                cut_message_id,
                Box::new(crate::session_authority_adapters::LaunchRegistration(
                    registration,
                )),
            )
            .await
        {
            ForkReply::Created(child) => match child.0.parse() {
                Ok(child_session_id) => ForkOutcome::Forked { child_session_id },
                Err(_) => {
                    // The supervisor already validated this id and registered the copy.
                    tracing::error!("registered fork id failed workspace validation");
                    ForkOutcome::Lost
                }
            },
            ForkReply::Unsupported => ForkOutcome::Unsupported,
            ForkReply::NotAsked | ForkReply::NotKept => {
                ForkOutcome::Refused(CommandRefusalCode::ForkUnavailable)
            }
            ForkReply::Refused => ForkOutcome::Refused(CommandRefusalCode::ForkRefused),
            ForkReply::Lost => ForkOutcome::Lost,
        }
    }
}
