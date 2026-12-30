//! Drives policy reads, timer expiry and prompt submissions for one endpoint.
use super::{
    Arc, CacheWarmEffect, CacheWarmEvent, CacheWarmMachine, CancellationToken, ClockInstant,
    InputId, InvalidatedScopes, Ordering, PolicyWarmCadence, SessionId, SessionRef,
    SessionWarmCell, SettingValueId, WarmFireDecision, WarmInner, WarmModelFence, WarmPolicyLookup,
    WarmRun, WarmScheduleDecision, WarmTimerKind, lock, machine_instant,
};

struct ManagedWarmTimer {
    epoch: u64,
    kind: WarmTimerKind,
    deadline: ClockInstant,
    model: WarmModelFence,
}

async fn wait_policy_retry(
    clock: &dyn router_clock::RuntimeClock,
    shutdown: &CancellationToken,
    cancel: &CancellationToken,
    delay: std::time::Duration,
) -> bool {
    let at = clock.monotonic_now().after(delay);
    tokio::select! {
        biased;
        () = shutdown.cancelled() => false,
        () = cancel.cancelled() => false,
        () = clock.sleep_until(at) => true,
    }
}

impl WarmInner {
    pub(super) fn spawn_policy_resolve(
        self: &Arc<Self>,
        session_id: String,
        run: WarmRun,
        epoch: u64,
        cancel: CancellationToken,
    ) {
        let task =
            tokio::spawn(Arc::clone(self).run_policy_resolve(session_id, run, epoch, cancel));
        self.record_task(task);
    }

    fn apply_lookup_to_cell(
        cell: &mut SessionWarmCell,
        lookup: WarmPolicyLookup,
        invalidated: &InvalidatedScopes,
    ) -> Option<Option<PolicyWarmCadence>> {
        match lookup {
            WarmPolicyLookup::Resolved(policy) => {
                cell.ever_confirmed = true;
                if policy.scope.is_some() {
                    cell.scope = policy.scope;
                }
                Some(policy.cadence)
            }
            WarmPolicyLookup::Unavailable { scope } => {
                if cell.scope.is_none() && scope.is_some() {
                    cell.scope = scope;
                }
                if !cell.ever_confirmed {
                    if invalidated.matches(cell.scope.as_ref()) {
                        cell.managed.mark_stale();
                    } else {
                        cell.managed.restore_unresolved();
                    }
                }
                None
            }
        }
    }

    /// Asks Central for the session's policy under the model it runs now, and
    /// returns that model with the answer so the caller can fence a reply that
    /// outlived a model change.
    async fn fetch_central_policy(
        &self,
        session_id: &str,
        run: WarmRun,
        cancel: &CancellationToken,
    ) -> (WarmPolicyLookup, Option<SettingValueId>) {
        let asked_model = self.models.model_for_run(&self.endpoint, session_id, run);
        let lookup = self
            .lookup_central_policy(session_id, asked_model.clone(), cancel)
            .await;
        (lookup, asked_model)
    }

    async fn lookup_central_policy(
        &self,
        session_id: &str,
        asked_model: Option<SettingValueId>,
        cancel: &CancellationToken,
    ) -> WarmPolicyLookup {
        if self.shutdown.is_cancelled() || cancel.is_cancelled() {
            return WarmPolicyLookup::Unavailable { scope: None };
        }
        let Some(resolver) = self.policy_resolver.get() else {
            return WarmPolicyLookup::Unavailable { scope: None };
        };
        let Ok(session_id_value) = SessionId::try_from(session_id.to_owned()) else {
            return WarmPolicyLookup::Unavailable { scope: None };
        };
        #[cfg(test)]
        self.permit_wait_entered.notify_waiters();
        let _permit = tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return WarmPolicyLookup::Unavailable { scope: None },
            () = cancel.cancelled() => return WarmPolicyLookup::Unavailable { scope: None },
            acquired = self.resolve_permits.acquire() => {
                let Ok(permit) = acquired else {
                    return WarmPolicyLookup::Unavailable { scope: None };
                };
                permit
            }
        };
        if self.shutdown.is_cancelled() || cancel.is_cancelled() {
            return WarmPolicyLookup::Unavailable { scope: None };
        }
        let target = SessionRef {
            endpoint: self.endpoint.clone(),
            session_id: session_id_value,
        };
        tokio::select! {
            biased;
            () = self.shutdown.cancelled() => WarmPolicyLookup::Unavailable { scope: None },
            () = cancel.cancelled() => WarmPolicyLookup::Unavailable { scope: None },
            resolved = resolver.resolve_policy(target, self.harness, asked_model) => resolved,
        }
    }

    async fn run_policy_resolve(
        self: Arc<Self>,
        session_id: String,
        run: WarmRun,
        mut epoch: u64,
        mut cancel: CancellationToken,
    ) {
        use futures_util::StreamExt as _;
        let mut owed = None;
        loop {
            let (mut resolved, asked_model) =
                self.fetch_central_policy(&session_id, run, &cancel).await;
            let mut retry_attempt = if owed.is_some() {
                super::POLICY_RETRIES.len()
            } else {
                0
            };
            while matches!(resolved, WarmPolicyLookup::Unavailable { .. }) {
                // A refresh during the delay cancels the timer. Finish the old
                // epoch below so the cell can release its coalesced refresh.
                let timer = cancel.child_token();
                let delay = {
                    let state = lock(&self.sessions);
                    let Some(cell) = state.sessions.get(&session_id) else {
                        return;
                    };
                    let mut cell = lock(cell);
                    if self.stopped.load(Ordering::SeqCst)
                        || cancel.is_cancelled()
                        || cell.run != run
                    {
                        return;
                    }
                    if cell.managed.epoch() != epoch
                        || !self.still_runs(&session_id, run, asked_model.as_ref())
                    {
                        break;
                    }
                    let Some(delay) = super::POLICY_RETRIES.get(retry_attempt) else {
                        // Apply the compiled fallback before parking for link health.
                        break;
                    };
                    cell.timer = Some(timer.clone());
                    *delay
                };
                retry_attempt += 1;
                if !wait_policy_retry(self.clock.as_ref(), &self.shutdown, &timer, delay).await
                    || timer.is_cancelled()
                    || !self.still_runs(&session_id, run, asked_model.as_ref())
                {
                    break;
                }
                resolved = self
                    .lookup_central_policy(&session_id, asked_model.clone(), &timer)
                    .await;
            }
            let unavailable = matches!(resolved, WarmPolicyLookup::Unavailable { .. });
            let next_round = {
                let state = lock(&self.sessions);
                let Some(cell_ref) = state.sessions.get(&session_id).map(Arc::clone) else {
                    return;
                };
                let mut cell = lock(&cell_ref);
                if self.stopped.load(Ordering::SeqCst) || cancel.is_cancelled() || cell.run != run {
                    return;
                }
                // A reply for a model the session no longer runs answers nothing; the model
                // change already marked the policy stale and queued a refresh for the new one.
                let current = cell.managed.epoch() == epoch
                    && self.still_runs(&session_id, run, asked_model.as_ref());
                let model = WarmModelFence::Authorized(asked_model);
                let cadence = if current {
                    cell.resolved_model =
                        matches!(resolved, WarmPolicyLookup::Resolved(_)).then(|| model.clone());
                    Self::apply_lookup_to_cell(&mut cell, resolved, &state.invalidated_scopes)
                } else {
                    None
                };
                drop(state);
                let now = machine_instant(self.clock.as_ref());
                let (decision, follow_up) = cell.managed.apply_resolved_policy(epoch, now, cadence);
                match decision {
                    WarmScheduleDecision::IgnoreStale => {}
                    WarmScheduleDecision::Disarm => cell.disarm(),
                    // A first lookup outage can arm the compiled cadence for this model.
                    // Only a Central answer can be reused at the next turn end.
                    WarmScheduleDecision::Arm { .. }
                        if !current || (cell.ever_confirmed && cell.resolved_model.is_none()) =>
                    {
                        cell.disarm()
                    }
                    WarmScheduleDecision::Arm { at, kind, epoch } => {
                        self.arm_managed_timer(
                            &mut cell,
                            &session_id,
                            epoch,
                            kind,
                            super::warm_history::deadline(at),
                            model,
                        );
                    }
                }
                follow_up.map(|next_epoch| {
                    let next_cancel = self.replace_resolve_cancel(&mut cell);
                    (next_epoch, next_cancel)
                })
            };
            match next_round {
                Some((next_epoch, next_cancel)) => {
                    owed = None;
                    epoch = next_epoch;
                    cancel = next_cancel;
                }
                None if unavailable => {
                    if owed.is_none() {
                        owed = self
                            .policy_resolver
                            .get()
                            .and_then(|resolver| resolver.owed_retry_wake());
                    }
                    let Some(stream) = &mut owed else { return };
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => return,
                        wake = stream.next() => if wake.is_none() {return},
                    }
                    let Some(Some((_, next_epoch, next_cancel))) =
                        self.cell_for_run(&session_id, run, |cell| {
                            if cancel.is_cancelled() || cell.managed.epoch() != epoch {
                                return None;
                            }
                            self.invalidate_cached_policy(cell)
                        })
                    else {
                        return;
                    };
                    epoch = next_epoch;
                    cancel = next_cancel;
                }
                None => return,
            }
        }
    }

    pub(super) fn schedule_cached(
        self: &Arc<Self>,
        cell: &mut SessionWarmCell,
        session_id: &str,
        epoch: u64,
        now: provider_session_machines::MonotonicInstant,
    ) {
        let (schedule, _) = cell.managed.apply_resolved_policy(epoch, now, None);
        if let WarmScheduleDecision::Arm { at, kind, epoch } = schedule
            && let Some(model) = cell.resolved_model.clone()
        {
            self.arm_managed_timer(
                cell,
                session_id,
                epoch,
                kind,
                super::warm_history::deadline(at),
                model,
            );
        }
    }

    fn arm_managed_timer(
        self: &Arc<Self>,
        cell: &mut SessionWarmCell,
        session_id: &str,
        epoch: u64,
        kind: WarmTimerKind,
        deadline: ClockInstant,
        model: WarmModelFence,
    ) {
        cell.disarm();
        let timer = self.shutdown.child_token();
        cell.timer = Some(timer.clone());
        let task = tokio::spawn(Arc::clone(self).run_managed_timer(
            session_id.to_owned(),
            cell.run,
            ManagedWarmTimer {
                epoch,
                kind,
                deadline,
                model,
            },
            timer,
        ));
        #[cfg(test)]
        {
            cell.timer_task = Some(task.id());
        }
        self.record_task(task);
    }

    async fn run_managed_timer(
        self: Arc<Self>,
        session_id: String,
        run: WarmRun,
        schedule: ManagedWarmTimer,
        timer: CancellationToken,
    ) {
        let ManagedWarmTimer {
            epoch,
            kind,
            deadline,
            model,
        } = schedule;
        tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return,
            () = timer.cancelled() => return,
            () = self.clock.sleep_until(deadline) => {}
        }
        let submission = {
            let state = lock(&self.sessions);
            let Some(cell_ref) = state.sessions.get(&session_id).map(Arc::clone) else {
                return;
            };
            let mut cell = lock(&cell_ref);
            if self.stopped.load(Ordering::SeqCst) || timer.is_cancelled() || cell.run != run {
                return;
            }
            if !model.admits(
                self.models
                    .model_for_run(&self.endpoint, &session_id, run)
                    .as_ref(),
            ) {
                return;
            }
            cell.timer = None;
            drop(state);
            let now = machine_instant(self.clock.as_ref());
            match kind {
                WarmTimerKind::FireWarm => {
                    match cell
                        .managed
                        .evaluate_fire_timer(epoch, now, InputId::generate())
                    {
                        WarmFireDecision::IgnoreStale | WarmFireDecision::Suppressed => None,
                        WarmFireDecision::Rearm { at, kind, epoch } => {
                            self.arm_managed_timer(
                                &mut cell,
                                &session_id,
                                epoch,
                                kind,
                                super::warm_history::deadline(at),
                                model,
                            );
                            None
                        }
                        WarmFireDecision::SubmitWarm { input } => {
                            let (attempt_id, fence) = cell.begin_submission(&self.shutdown);
                            Some((input, attempt_id, fence, model))
                        }
                    }
                }
            }
        };
        let Some((input_id, attempt_id, fence, model)) = submission else {
            return;
        };
        // The owner rechecks the timer's model at submission, including for fallback prompts.
        self.submit_warm(&session_id, run, attempt_id, input_id, fence, model)
            .await;
    }

    pub(super) fn apply_standalone(
        self: &Arc<Self>,
        cell: &mut SessionWarmCell,
        session_id: &str,
        event: CacheWarmEvent,
    ) -> Option<InputId> {
        let (next, effects) = CacheWarmMachine::apply(&cell.standalone, event)?;
        cell.standalone = next;
        let mut submit = None;
        for effect in effects {
            match effect {
                CacheWarmEffect::ArmTimer { at } => {
                    cell.disarm();
                    let timer = self.shutdown.child_token();
                    cell.timer = Some(timer.clone());
                    let task = tokio::spawn(Arc::clone(self).run_standalone_timer(
                        session_id.to_owned(),
                        cell.run,
                        timer,
                        super::warm_history::deadline(at),
                    ));
                    self.record_task(task);
                }
                CacheWarmEffect::Disarm => cell.disarm(),
                CacheWarmEffect::SubmitWarm { input } => submit = Some(input),
            }
        }
        submit
    }

    async fn run_standalone_timer(
        self: Arc<Self>,
        session_id: String,
        run: WarmRun,
        timer: CancellationToken,
        deadline: ClockInstant,
    ) {
        tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return,
            () = timer.cancelled() => return,
            () = self.clock.sleep_until(deadline) => {}
        }
        let Some(cadence) = self.standalone_cadence else {
            return;
        };
        let submission = {
            let Some(cell_ref) = lock(&self.sessions)
                .sessions
                .get(&session_id)
                .map(Arc::clone)
            else {
                return;
            };
            let mut cell = lock(&cell_ref);
            if self.stopped.load(Ordering::SeqCst) || timer.is_cancelled() || cell.run != run {
                return;
            }
            cell.timer = None;
            let event = CacheWarmEvent::TimerFired {
                input: InputId::generate(),
                at: machine_instant(self.clock.as_ref()),
                cadence,
            };
            self.apply_standalone(&mut cell, &session_id, event)
                .map(|input| {
                    let (attempt_id, fence) = cell.begin_submission(&self.shutdown);
                    (input, attempt_id, fence)
                })
        };
        let Some((input_id, attempt_id, fence)) = submission else {
            return;
        };
        self.submit_warm(
            &session_id,
            run,
            attempt_id,
            input_id,
            fence,
            WarmModelFence::AnyModel,
        )
        .await;
    }

    /// Managed prompts are fenced to the model at lookup. Standalone prompts allow any model.
    async fn submit_warm(
        self: &Arc<Self>,
        session_id: &str,
        run: WarmRun,
        attempt_id: u64,
        input_id: InputId,
        fence: CancellationToken,
        model: WarmModelFence,
    ) {
        let managed = matches!(model, WarmModelFence::Authorized(_));
        let Ok(session_id_value) = SessionId::try_from(session_id.to_owned()) else {
            return;
        };
        let target = SessionRef {
            endpoint: self.endpoint.clone(),
            session_id: session_id_value,
        };
        let submitted = tokio::select! {
            biased;
            () = self.shutdown.cancelled() => return,
            submitted = self.submitter.submit_warm_prompt(target, run, input_id.clone(), fence, model) => submitted,
        };
        match submitted {
            Ok(()) => {
                tracing::info!(event="keep_warm_sent", endpoint=?self.endpoint.endpoint_id, session_id)
            }
            Err(reason) => {
                tracing::debug!(event="keep_warm_refused", endpoint=?self.endpoint.endpoint_id, session_id, ?reason)
            }
        }
        if let Some(cell_ref) = lock(&self.sessions)
            .sessions
            .get(session_id)
            .map(Arc::clone)
        {
            let mut cell = lock(&cell_ref);
            if cell.run == run {
                if submitted.is_err() && managed {
                    cell.managed.forget_pending_warm_input(&input_id);
                }
                if cell
                    .active_submission
                    .as_ref()
                    .is_some_and(|(active_id, _)| *active_id == attempt_id)
                {
                    cell.active_submission = None;
                    if submitted.is_err() {
                        if managed {
                            cell.managed.warm_refused(&input_id);
                        } else {
                            let _ = self.apply_standalone(
                                &mut cell,
                                session_id,
                                CacheWarmEvent::WarmRefused,
                            );
                        }
                    }
                }
            }
        }
    }
}
