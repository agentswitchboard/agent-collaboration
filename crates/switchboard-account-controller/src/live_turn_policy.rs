use super::{
    AccountAdapterRegistry, AccountController, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookPort, ControllerError, Event, PoolRequest, Reason, SelectionCandidate,
    SessionPinStorePort, SessionRef, acquire_pinned_profile, time_left,
};

impl<
    Store: AccountProfileStorePort,
    Pins: SessionPinStorePort,
    Hooks: AccountRouterHookPort,
    Adapters: AccountAdapterRegistry,
> AccountController<Store, Pins, Hooks, Adapters>
{
    /// Notices can start a paid turn. Check the target's own policy without
    /// probing, emitting another notice, reserving load or spending a credit.
    pub async fn notice_credit_block(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<Reason>, ControllerError> {
        use switchboard_account_contracts::{
            AdapterPortError, CreditUsagePolicy, PinnedModelLimit,
        };
        let profile = self
            .store
            .load_profile(id)
            .await?
            .ok_or(ControllerError::OutsideScope)?;
        if profile.credit_usage_policy == CreditUsagePolicy::Allow {
            return Ok(None);
        }
        let usage = self.known_usage(id)?;
        let Some(quota) = &usage.quota else {
            return Ok(None);
        };
        let now = self.now();
        // An overage rejection can arrive before the supporting usage windows.
        if quota.spend_control_reached == Some(true) && quota.reset_at_ms.is_none_or(|at| at > now)
        {
            return Ok(Some(Reason::SpendControlReached));
        }
        let cache = self
            .runtime
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?;
        let runtime = cache.get(&id).ok_or(AdapterPortError::Unavailable)?;
        let candidate = runtime.candidate(profile, usage);
        Ok(switchboard_account_machines::pinned_model_credits_blocked(
            &candidate,
            now,
            PinnedModelLimit::AnyBucket,
        )
        .then_some(Reason::CreditsBlockedByPolicy))
    }

    /// A live session already owns its load. Only a paid-credit refusal
    /// needs a pool snapshot to tell the caller about failover headroom.
    pub async fn check_live_session_turn_policy(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        model_limit: switchboard_account_contracts::PinnedModelLimit<'_>,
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
        self.check_live_turn_policy_on(request, session, pin, model_limit)
            .await?;
        Ok(pin)
    }

    /// The same check for a session whose account the caller already knows. A thread that a
    /// person forked has no row, so no pin could be looked up for it.
    pub async fn check_live_turn_policy_on(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        pin: AccountProfileId,
        model_limit: switchboard_account_contracts::PinnedModelLimit<'_>,
    ) -> Result<(), ControllerError> {
        if session.machine_id != request.scope.machine_id || !request.authorized() {
            return Err(ControllerError::OutsideScope);
        }
        let profile = self
            .store
            .load_profile(pin)
            .await?
            .filter(|p| p.profile_id == pin && request.allows(p))
            .ok_or(ControllerError::OutsideScope)?;
        let at = self.now();
        let known = self.known_usage(pin)?;
        let cached = self
            .runtime
            .lock()
            .map_err(|_| switchboard_account_contracts::AdapterPortError::Unavailable)?
            .get(&pin)
            .filter(|cached| (0..=300_000).contains(&at.saturating_sub(cached.observed_at_ms)))
            .map(|cached| cached.candidate(profile.clone(), known));
        let mut candidate = match cached {
            Some(candidate)
                if candidate.principal
                    == switchboard_account_machines::PrincipalHealth::Authenticated
                    && candidate.runtime_alive =>
            {
                self.adapters.check_cached_dispatch(&profile).await?;
                candidate
            }
            _ => {
                self.probe_candidate(
                    profile,
                    at,
                    std::sync::Arc::new(tokio::sync::Notify::new()),
                    super::ProbePurpose::Pinned(pin),
                )
                .await?
            }
        };
        let now = self.now();
        // An observation may have arrived while reading run-rate history.
        candidate.quota = self.quota_health(pin)?;
        self.apply_login_refusal(&mut candidate)?;
        {
            let balancer = self.lock()?;
            Self::sample_load(&balancer, std::slice::from_mut(&mut candidate), now);
        }
        acquire_pinned_profile(&candidate, request.requester.clone()).map_err(|err| {
            crate::PinnedRefusal::new(&candidate, err.reason, request.limit_id, now)
        })?;
        if !switchboard_account_machines::pinned_model_credits_blocked(&candidate, now, model_limit)
        {
            return Ok(());
        }
        // Reuse fresh observations for headroom without probing the pin twice.
        let mut pool = vec![candidate.clone()];
        let mut complete = true;
        for sibling in self
            .store
            .list_profiles(request.scope.harness)
            .await?
            .into_iter()
            .filter(|p| p.profile_id != pin && request.allows(p))
        {
            let known = self.known_usage(sibling.profile_id)?;
            let cached = self
                .runtime
                .lock()
                .map_err(|_| switchboard_account_contracts::AdapterPortError::Unavailable)?
                .get(&sibling.profile_id)
                .filter(|entry| (0..=300_000).contains(&now.saturating_sub(entry.observed_at_ms)))
                .map(|entry| entry.candidate(sibling.clone(), known));
            pool.push(match cached {
                Some(value) => value,
                None => {
                    let waiting = std::sync::Arc::new(tokio::sync::Notify::new());
                    let probe = self.probe_candidate(
                        sibling,
                        now,
                        waiting.clone(),
                        super::ProbePurpose::Observation,
                    );
                    tokio::select! {
                        result = probe => result?,
                        () = waiting.notified() => { complete = false; continue; }
                    }
                }
            });
        }
        {
            let balancer = self.lock()?;
            Self::sample_load(&balancer, &mut pool, now);
        }
        let reason = Reason::CreditsBlockedByPolicy;
        self.report_pinned_exhaustion(request, session, &candidate, (&pool, complete), reason, now)
            .await?;
        Err(crate::PinnedRefusal::new(&candidate, reason, request.limit_id, now).into())
    }

    pub(super) async fn report_pinned_exhaustion(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        candidate: &SelectionCandidate,
        (pool, complete): (&[SelectionCandidate], bool),
        event_reason: Reason,
        now: i64,
    ) -> Result<(), ControllerError> {
        if switchboard_account_machines::AllowanceReason::try_from(event_reason).is_err() {
            return Err(
                crate::PinnedRefusal::new(candidate, event_reason, request.limit_id, now).into(),
            );
        }
        let id = candidate.profile_id;
        let reset = candidate.earliest_blocking_reset(request.limit_id, now);
        let available_siblings = pool
            .iter()
            .filter(|c| c.profile_id != id && request.health(c, now).is_ok())
            .count();
        let headroom = available_siblings != 0;
        if complete && !headroom {
            let _ = self.report_if_empty(request, pool, now).await;
        }
        let _ = self
            .hooks
            .emit(Event::SessionPinnedAccountExhausted {
                event_id: self.event_id(now)?,
                harness: request.scope.harness,
                session: session.clone(),
                owner_person_id: request.scope.owner_person_id.clone(),
                label: candidate.label.clone(),
                available_siblings,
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
