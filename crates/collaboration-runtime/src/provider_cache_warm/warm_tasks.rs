//! Drives policy reads, timer expiry and prompt submissions for one endpoint.
use super::{
    Arc, CancellationToken, ClockInstant, Effect, Event, InputId, InvalidatedScopes, Ordering,
    PolicySlot, PolicyWarmCadence, SessionId, SessionRef, SessionWarmCell, SettingValueId,
    WarmInner, WarmModelFence, WarmPolicyLookup, WarmRun, lock, warm_instant,
};

struct ManagedWarmTimer {
    epoch: u64,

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
        &self,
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
                        cell.machine.policy = PolicySlot::Stale;
                    } else {
                        cell.machine.policy = PolicySlot::Unresolved {
                            fallback: self.managed_fallback,
                        };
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
                    if cell.machine.epoch != epoch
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
                let current = cell.machine.epoch == epoch
                    && self.still_runs(&session_id, run, asked_model.as_ref());
                let model = WarmModelFence::Authorized(asked_model);
                let cadence = if current {
                    cell.resolved_model =
                        matches!(resolved, WarmPolicyLookup::Resolved(_)).then(|| model.clone());
                    self.apply_lookup_to_cell(&mut cell, resolved, &state.invalidated_scopes)
                } else {
                    None
                };
                drop(state);
                let now = warm_instant(self.clock.as_ref());
                let effects = cell.machine.apply(Event::PolicyResolved {
                    epoch,
                    now,
                    resolved: cadence,
                });
                let mut follow_up = None;
                for effect in effects {
                    if let Effect::ResolvePolicy { epoch } = effect {
                        follow_up = Some(epoch);
                    } else {
                        self.execute_effect(&mut cell, &session_id, effect, model.clone());
                    }
                }
                epoch = cell.machine.epoch;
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
                            if cancel.is_cancelled() || cell.machine.epoch != epoch {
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

    pub(super) fn apply_event(
        self: &Arc<Self>,
        cell: &mut SessionWarmCell,
        id: &str,
        event: Event,
        model: WarmModelFence,
    ) -> Option<(InputId, u32)> {
        let mut submission = None;
        for effect in cell.machine.apply(event) {
            if let Effect::SubmitWarm {
                input,
                previous_pings,
            } = effect
            {
                submission = Some((input, previous_pings));
            } else {
                self.execute_effect(cell, id, effect, model.clone());
            }
        }
        submission
    }

    fn execute_effect(
        self: &Arc<Self>,
        cell: &mut SessionWarmCell,
        id: &str,
        effect: Effect,
        model: WarmModelFence,
    ) {
        match effect {
            Effect::Disarm => cell.disarm(),
            Effect::ResolvePolicy { epoch } => {
                let cancel = self.replace_resolve_cancel(cell);
                self.spawn_policy_resolve(id.to_owned(), cell.run, epoch, cancel);
            }
            Effect::ArmTimer { deadline, epoch } => self.arm_managed_timer(
                cell,
                id,
                epoch,
                ClockInstant::ZERO.after(deadline.elapsed()),
                model,
            ),
            Effect::RecordWarmPingMetric(record) => super::record_ping(self.harness, id, record),
            Effect::PersistWarmState {
                anchor,
                input,
                stopped,
            } => self.persist_progress(id, anchor, input, stopped),
            Effect::SubmitWarm { .. } => {}
        }
    }
    fn arm_managed_timer(
        self: &Arc<Self>,
        cell: &mut SessionWarmCell,
        session_id: &str,
        epoch: u64,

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
            let now = warm_instant(self.clock.as_ref());
            self.apply_event(
                &mut cell,
                &session_id,
                Event::TimerFired {
                    epoch,
                    now,
                    input: InputId::generate(),
                },
                model.clone(),
            )
            .map(|(input, count)| {
                let (attempt, fence) = cell.begin_submission(&self.shutdown);
                (input, count, attempt, fence)
            })
        };
        let Some((input, count, attempt, fence)) = submission else {
            return;
        };
        self.submit_warm(&session_id, run, attempt, (input, count), fence, model)
            .await;
    }

    /// Managed prompts are fenced to the model at lookup. Standalone prompts allow any model.
    async fn submit_warm(
        self: &Arc<Self>,
        session_id: &str,
        run: WarmRun,
        attempt_id: u64,
        submission: (InputId, u32),
        fence: CancellationToken,
        model: WarmModelFence,
    ) {
        let (input_id, previous_pings) = submission;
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
            submitted = self.submitter.submit_warm_prompt(target, run, previous_pings, input_id.clone(), fence, model) => submitted,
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
                if cell
                    .active_submission
                    .as_ref()
                    .is_some_and(|(active, _)| *active == attempt_id)
                {
                    cell.active_submission = None;
                }
                if submitted.is_err() {
                    cell.machine.apply(Event::WarmRefused { input: input_id });
                }
            }
        }
    }
}
