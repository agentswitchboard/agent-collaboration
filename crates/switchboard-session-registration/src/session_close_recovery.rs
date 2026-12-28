//! Reconcile both mirrors on link attachment. An absent row is only
//! evidence of a Reopen after both the closed and ended walks finish.
use crate::{
    CALL_BUDGET, ProviderSessionRegistration, attachment_uses_link,
    interactive_session_credentials::{credential_uses_enrollment, stored_session_ref},
    session_control_contract::{SessionCloseReopenError as Failure, closed_state},
    session_control_lanes::PendingReopens,
};
use central_link_protocol::session_lifecycle_rpc::ListClosedMachineSessionsRpc;
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{ClosedMachineSessions, ClosedMachineSessionsPage};
use std::collections::BTreeMap;
use switchboard_message_system::{CentralWorkOutcome, RegisteredWorkLink};
use switchboard_session_store_contracts::SessionDesiredState;

fn valid_page(request: &ClosedMachineSessions, page: &ClosedMachineSessionsPage) -> bool {
    if page.sessions.len() > usize::from(request.limit.get()) {
        return false;
    }
    let mut prior = request
        .after_closed_at
        .as_ref()
        .zip(request.after_session_id.as_ref());
    for row in &page.sessions {
        let key = (&row.closed_at, &row.central_session_id);
        if prior.is_some_and(|previous| previous >= key) {
            return false;
        }
        prior = Some(key);
    }
    page.next.as_ref().is_none_or(|next| {
        !page.sessions.is_empty() && prior == Some((&next.closed_at, &next.central_session_id))
    })
}

impl ProviderSessionRegistration {
    pub(super) async fn apply_interactive_ending(
        &self,
        link: &RegisteredWorkLink,
        walk: &PendingReopens,
        target: &SessionRef,
        session: fleet_identity_protocol::EndedSession,
    ) -> Result<(), Failure> {
        let Some(_lease) = self.session_controls.recovery(&walk.walk, target).await else {
            return Err(Failure::OutcomeUnknown);
        };
        let credential = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(&session.central_session_id)
            .await
            .map_err(|_| Failure::Unavailable)?
            .ok_or(Failure::Unavailable)?;
        let binding = self.control_target(link, credential).await?;
        if &binding.session != target || binding.address.session_id != session.agent_session_id {
            return Err(Failure::OutcomeUnknown);
        }
        self.mirror_control_ending(link, &binding, session.settlement)
            .await?;
        Ok(())
    }

    async fn pending_reopens(&self, link: &RegisteredWorkLink) -> Result<PendingReopens, Failure> {
        let walk = self.session_controls.begin_walk();
        let mut targets = BTreeMap::new();
        let enrollment = link.enrollment();
        let managed = self
            .store
            .lock()
            .await
            .closed_provider_sessions(enrollment.enrollment_id.as_str())
            .await
            .map_err(|_| Failure::Unavailable)?;
        for row in managed {
            if attachment_uses_link(&row.attachment, link) {
                targets.insert(row.binding.central_session_id, row.target);
            }
        }
        let interactive = self
            .credentials
            .lock()
            .await
            .closed_session_credentials(enrollment.enrollment_id.as_str())
            .await
            .map_err(|_| Failure::Unavailable)?;
        for row in interactive {
            if credential_uses_enrollment(&row, enrollment) {
                let session = stored_session_ref(&row).ok_or(Failure::Unavailable)?;
                if targets.insert(row.central_session_id, session).is_some() {
                    return Err(Failure::Unavailable);
                }
            }
        }
        Ok(PendingReopens { walk, targets })
    }

    pub(super) async fn catch_up_closed_sessions<Close: Future<Output = ()>>(
        &self,
        link: &RegisteredWorkLink,
        close_local: &impl Fn(SessionRef) -> Close,
    ) -> Result<PendingReopens, Failure> {
        let mut pending = self.pending_reopens(link).await?;
        let mut request = ClosedMachineSessions {
            after_closed_at: None,
            after_session_id: None,
            limit: Default::default(),
        };
        let deadline = self.clock.monotonic_now().after(CALL_BUDGET);
        loop {
            let CentralWorkOutcome::Answered(page) = self
                .calls
                .call_on::<ListClosedMachineSessionsRpc>(
                    link,
                    link.enrollment().organization_id.clone(),
                    request.clone(),
                    deadline,
                )
                .await
            else {
                return Err(Failure::Unavailable);
            };
            if !valid_page(&request, &page) {
                return Err(Failure::OutcomeUnknown);
            }
            for row in page.sessions {
                let prior = pending.targets.remove(&row.central_session_id);
                let Some(credential) = self
                    .credentials
                    .lock()
                    .await
                    .lookup_session_credential_by_central_id(&row.central_session_id)
                    .await
                    .map_err(|_| Failure::Unavailable)?
                else {
                    if prior.is_some() {
                        return Err(Failure::Unavailable);
                    }
                    continue;
                };
                if credential.agent_session_id != row.agent_session_id {
                    return Err(Failure::OutcomeUnknown);
                }
                let binding = self.control_target(link, credential).await?;
                let Some(_lease) = self
                    .session_controls
                    .recovery(&pending.walk, &binding.session)
                    .await
                else {
                    continue;
                };
                self.mirror_session_state(link, &binding, closed_state(&row.closed_at)?)
                    .await?;
                self.calls
                    .stop_waiting_notices_for_closed_session(&binding.address)
                    .await
                    .map_err(|_| Failure::OutcomeUnknown)?;
                close_local(binding.session).await;
            }
            let Some(next) = page.next else {
                return Ok(pending);
            };
            request.after_closed_at = Some(next.closed_at);
            request.after_session_id = Some(next.central_session_id);
        }
    }

    pub(super) async fn apply_confirmed_reopens<Reopen: Future<Output = ()>>(
        &self,
        link: &RegisteredWorkLink,
        pending: PendingReopens,
        reopen: &impl Fn(SessionRef) -> Reopen,
    ) -> Result<(), Failure> {
        for (central_id, target) in pending.targets {
            let Some(_lease) = self.session_controls.recovery(&pending.walk, &target).await else {
                continue;
            };
            let credential = self
                .credentials
                .lock()
                .await
                .lookup_session_credential_by_central_id(&central_id)
                .await
                .map_err(|_| Failure::Unavailable)?
                .ok_or(Failure::Unavailable)?;
            let binding = self.control_target(link, credential).await?;
            if binding.session != target {
                return Err(Failure::OutcomeUnknown);
            }
            self.mirror_session_state(link, &binding, SessionDesiredState::Open)
                .await?;
            reopen(target).await;
        }
        Ok(())
    }
}
