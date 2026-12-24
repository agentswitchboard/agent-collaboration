use super::{
    AccountAdapterRegistry, AccountController, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookPort, ControllerError, Event, PinnedProfileError, PoolRequest, Reason,
    SelectionCandidate, SessionPinStorePort, SessionRef, acquire_pinned_profile,
    pinned_credits_blocked_by_policy, time_left,
};

impl<
    Store: AccountProfileStorePort,
    Pins: SessionPinStorePort,
    Hooks: AccountRouterHookPort,
    Adapters: AccountAdapterRegistry,
> AccountController<Store, Pins, Hooks, Adapters>
{
    /// A live session already owns its load. Only a paid-credit refusal
    /// needs a pool snapshot to tell the caller about failover headroom.
    pub async fn check_live_session_turn_policy(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
    ) -> Result<AccountProfileId, ControllerError> {
        if session.machine_id != request.scope.machine_id || !request.authorized() {
            return Err(ControllerError::OutsideScope);
        }
        self.require_session_harness(session, request.scope.harness)
            .await?;
        let pin = self
            .harness_pin(session)
            .await?
            .ok_or(ControllerError::OutsideScope)?;
        let profile = self
            .store
            .load_profile(pin)
            .await?
            .filter(|p| p.profile_id == pin && request.allows(p))
            .ok_or(ControllerError::OutsideScope)?;
        let mut candidate = self.candidate(profile, self.now()).await?;
        let now = self.now();
        // An observation may have arrived while reading run-rate history.
        candidate.quota = self.quota_health(pin)?;
        {
            let balancer = self.lock()?;
            Self::sample_load(&balancer, std::slice::from_mut(&mut candidate), now);
        }
        acquire_pinned_profile(&candidate, request.requester.clone())?;
        if !pinned_credits_blocked_by_policy(&candidate, now) {
            return Ok(pin);
        }
        let mut pool = self.pool(request, now).await?;
        {
            let balancer = self.lock()?;
            Self::sample_load(&balancer, &mut pool, now);
        }
        let reason = Reason::CreditsBlockedByPolicy;
        self.report_pinned_exhaustion(request, session, &candidate, &pool, reason, now)
            .await?;
        Err(PinnedProfileError {
            profile_id: pin,
            reason,
        }
        .into())
    }

    pub(super) async fn report_pinned_exhaustion(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        candidate: &SelectionCandidate,
        pool: &[SelectionCandidate],
        event_reason: Reason,
        now: i64,
    ) -> Result<(), ControllerError> {
        let id = candidate.profile_id;
        let reset = candidate.earliest_blocking_reset(request.limit_id, now);
        let headroom = pool
            .iter()
            .any(|c| c.profile_id != id && request.health(c, now).is_ok());
        if !headroom {
            let _ = self.report_if_empty(request, pool, now).await;
        }
        let _ = self
            .hooks
            .emit(Event::SessionPinnedAccountExhausted {
                event_id: self.event_id(now)?,
                harness: request.scope.harness,
                session: session.clone(),
                profile_id: id,
                reason: event_reason,
                load_snapshot: candidate.load_snapshot,
                reset_at_ms: reset,
                time_until_reset_ms: time_left(reset, now),
                failover_headroom_available: headroom,
                observed_at_ms: now,
            })
            .await;

        Ok(())
    }
}
