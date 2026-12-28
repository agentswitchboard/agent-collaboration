//! Reconnect and remote control recovery share a single walk over Central's session state.
use crate::{
    CALL_BUDGET, ProviderSessionRegistration, SessionCloseReopenError as Failure,
    attachment_uses_link, session_control_lanes::PendingReopens,
};
use central_link_protocol::session_lifecycle_rpc::EndedSessionsSinceRpc;
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{EndedSessionsPage, EndedSessionsSince, SessionSettlement};
use std::collections::BTreeMap;
use switchboard_message_system::{CentralWorkOutcome, RegisteredWorkLink};
use switchboard_session_store_contracts::{ProviderRegistrationState, ProviderSessionEnding};

fn valid_ending_page(request: &EndedSessionsSince, page: &EndedSessionsPage) -> bool {
    if page.sessions.len() > usize::from(request.limit.get()) {
        return false;
    }
    let mut prior = (&request.since, request.after.as_ref());
    for row in &page.sessions {
        let SessionSettlement::Ended { time, .. } = &row.settlement;
        let key = (time, Some(&row.central_session_id));
        if key <= prior {
            return false;
        }
        prior = key;
    }
    page.next
        .as_ref()
        .is_none_or(|next| !page.sessions.is_empty() && prior == (&next.since, Some(&next.after)))
}

impl ProviderSessionRegistration {
    pub(super) async fn sync_session_controls<Retire, Close, Reopen>(
        &self,
        link: &RegisteredWorkLink,
        retire: &impl Fn(SessionRef) -> Retire,
        close: &impl Fn(SessionRef) -> Close,
        reopen: &impl Fn(SessionRef) -> Reopen,
    ) -> Result<(), Failure>
    where
        Retire: Future<Output = ()>,
        Close: Future<Output = ()>,
        Reopen: Future<Output = ()>,
    {
        let _walk = self.sync_walk_lock.lock().await;
        if self.registered_link().as_ref().ok() != Some(link) {
            return Err(Failure::Unavailable);
        }
        let pending = self.catch_up_closed_sessions(link, close).await?;
        self.reconcile_endings(link, retire, Some(pending), close, reopen)
            .await?;
        if self.registered_link().as_ref().ok() != Some(link) {
            return Err(Failure::Unavailable);
        }
        Ok(())
    }

    pub(super) async fn catch_up_endings<
        Close: Future<Output = ()>,
        Reopen: Future<Output = ()>,
    >(
        &self,
        link: &RegisteredWorkLink,
        close_local: &impl Fn(SessionRef) -> Close,
        reopen: &impl Fn(SessionRef) -> Reopen,
    ) {
        let _walk = self.sync_walk_lock.lock().await;
        if let Err(error) = self
            .reconcile_endings(link, close_local, None, close_local, reopen)
            .await
        {
            tracing::warn!(%error, "session ending recovery incomplete");
        }
    }

    pub(crate) async fn reconcile_endings<
        Reversible: Future<Output = ()>,
        Close: Future<Output = ()>,
        Reopen: Future<Output = ()>,
    >(
        &self,
        link: &RegisteredWorkLink,
        close_local: &impl Fn(SessionRef) -> Close,
        mut pending: Option<PendingReopens>,
        close: &impl Fn(SessionRef) -> Reversible,
        reopen: &impl Fn(SessionRef) -> Reopen,
    ) -> Result<(), Failure> {
        let rows = self
            .store
            .lock()
            .await
            .unsettled_provider_registrations()
            .await
            .map_err(|_| Failure::Unavailable)?;
        let mut candidates = BTreeMap::new();
        for (target, state) in rows {
            if let ProviderRegistrationState::Registered {
                attachment,
                binding,
            } = state
                && attachment_uses_link(&attachment, link)
            {
                candidates.insert(binding.central_session_id, (target, attachment));
            }
        }
        if candidates.is_empty() && pending.as_ref().is_none_or(|walk| walk.targets.is_empty()) {
            return Ok(());
        }
        let mut request = EndedSessionsSince {
            since: "1970-01-01T00:00:00.000Z"
                .to_owned()
                .try_into()
                .map_err(|_| Failure::Unavailable)?,
            after: None,
            limit: Default::default(),
        };
        let deadline = self.clock.monotonic_now().after(CALL_BUDGET);
        let mut incomplete = false;
        loop {
            let CentralWorkOutcome::Answered(page) = self
                .calls
                .call_on::<EndedSessionsSinceRpc>(
                    link,
                    link.enrollment().organization_id.clone(),
                    request.clone(),
                    deadline,
                )
                .await
            else {
                return Err(Failure::Unavailable);
            };
            if !valid_ending_page(&request, &page) {
                return Err(Failure::OutcomeUnknown);
            }
            for session in page.sessions {
                if self.registered_link().as_ref().ok() != Some(link) {
                    return Err(Failure::Unavailable);
                }
                if let Some(walk) = &mut pending
                    && let Some(target) = walk.targets.remove(&session.central_session_id)
                    && !candidates.contains_key(&session.central_session_id)
                {
                    if let Err(error) = self
                        .apply_interactive_ending(link, walk, &target, session)
                        .await
                    {
                        incomplete = true;
                        tracing::warn!(%error, "skipped an interactive ending that could not be mirrored");
                        continue;
                    }
                    close_local(target).await;
                    continue;
                }
                let Some((target, attachment)) = candidates.remove(&session.central_session_id)
                else {
                    continue;
                };
                if session.agent_session_id.as_str() != String::from(target.session_id.clone()) {
                    incomplete = true;
                    tracing::warn!(id = %session.central_session_id, "skipped ending for a mismatched agent session");
                    continue;
                }
                let Ok(settlement) = crate::calls::stored_settlement(session.settlement) else {
                    incomplete = true;
                    tracing::warn!(id = %session.central_session_id, "skipped invalid session settlement");
                    continue;
                };
                let ending = ProviderSessionEnding::Settled {
                    central_session_id: session.central_session_id.clone(),
                    settlement,
                };
                // Keep a competing reopen out of the gap between the two store writes.
                let lease = self.session_controls.explicit(&target).await;
                if self.registered_link().as_ref().ok() != Some(link) {
                    return Err(Failure::Unavailable);
                }
                self.delete_credential_for(&target, Some(&session.central_session_id))
                    .await;
                let settled = self
                    .store
                    .lock()
                    .await
                    .settle_provider_registration(&target, &attachment, &ending, self.now_ms())
                    .await;
                drop(lease);
                if !matches!(settled, Ok(true)) {
                    incomplete = true;
                    tracing::warn!(id = %session.central_session_id, "skipped a provider ending that could not be mirrored");
                    continue;
                }
                self.forget_registration(&target);
                close_local(target).await;
            }
            if self.registered_link().as_ref().ok() != Some(link) {
                return Err(Failure::Unavailable);
            }
            let Some(next) = page.next else {
                break;
            };
            if pending.is_none() && candidates.is_empty() {
                break;
            }
            request.since = next.since;
            request.after = Some(next.after);
        }
        // Finish healthy siblings before reporting that Central still owes a sync.
        if let Some(pending) = pending {
            self.confirm_session_controls(link, pending, close_local, close, reopen)
                .await?;
        }
        if incomplete {
            return Err(Failure::Unavailable);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "session_control_sync_test.rs"]
pub(crate) mod tests;
