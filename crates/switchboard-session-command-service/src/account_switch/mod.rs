//! Session account commands join the session owner's lock and release fence.
mod effects;
mod projection;

use crate::{SessionCommandService, command_core::CommandCore};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
use switchboard_session_account_switch::machine::{
    Route, SwitchEffect as Effect, SwitchEvent as Event, SwitchRequest, SwitchState as State,
    TurnActivity,
};
use switchboard_session_account_switch::ports::{
    SwitchAddress, SwitchReceiptPort, SwitchStoreError,
};
use switchboard_session_calls::session_account::{
    AccountEligibility as Eligibility, AccountStateChangedPayload,
    AccountSwitchRefusalCode as Code, AccountSwitchTiming as Timing,
    AccountSwitchWarning as Warning, SessionAccountRoutingMode as Mode,
    SessionAccountSwitchOutcome as Outcome, SessionAccountSwitchRequest,
    SessionAccountSwitchState as View,
};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey};
use switchboard_session_read_service::ReleaseFence;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

type Admission = tokio::sync::OwnedMutexGuard<crate::command_core::OwnerState>;
struct PendingTurn {
    id: switchboard_session_payloads::TurnId,
    authority: switchboard_session_log::QueuedAuthority,
}

pub struct AccountSwitchRuntime {
    antigravity_shared_app_data_dir: Option<PathBuf>,
    #[cfg(feature = "test-support")]
    backup_barrier: Arc<Mutex<()>>,
    hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
    root: PathBuf,
    codex_home: PathBuf,
    proxy_claude: bool,
    store: Arc<Mutex<dyn SwitchReceiptPort>>,
    waiting: Mutex<BTreeMap<SessionLogKey, PendingTurn>>,
}

impl AccountSwitchRuntime {
    #[must_use]
    pub fn with_antigravity_shared_app_data_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.antigravity_shared_app_data_dir = dir;
        self
    }
    #[must_use]
    pub fn with_hub(
        mut self,
        hub: Arc<switchboard_session_events::ProviderSessionEventHub>,
    ) -> Self {
        self.hub = Some(hub);
        self
    }
    pub fn new(
        root: PathBuf,
        codex_home: PathBuf,
        proxy_claude: bool,
        store: Arc<Mutex<dyn SwitchReceiptPort>>,
    ) -> Self {
        Self {
            #[cfg(feature = "test-support")]
            backup_barrier: Arc::default(),
            root,
            antigravity_shared_app_data_dir: None,
            hub: None,
            codex_home,
            proxy_claude,
            store,
            waiting: Mutex::default(),
        }
    }
}

fn address(key: &SessionLogKey) -> Option<SwitchAddress<'_>> {
    let (service, endpoint, session) = key.hub_session()?;
    Some(SwitchAddress {
        service,
        endpoint,
        session,
        session_key: key.as_str(),
    })
}

impl CommandCore {
    pub(crate) async fn switch_held(&self, key: &SessionLogKey) -> bool {
        let (Some(runtime), Some(address)) = (self.accounts.get(), address(key)) else {
            return false;
        };
        !matches!(
            runtime
                .store
                .lock()
                .await
                .account_switch_state(&address)
                .await,
            Ok(State::Idle) | Err(SwitchStoreError::NotFound)
        )
    }
}

fn view(state: &State) -> View {
    match state.active() {
        None => View::Idle,
        Some((r, phase)) => {
            let pending = match state {
                State::RollbackPending { last_error, .. } => Some(last_error),
                State::RollingBack(r) | State::QuiescingTargetForRollback(r) => {
                    r.pending_reason.as_ref()
                }
                _ => None,
            };
            if let Some(last_error) = pending
                && let Route::Antigravity { from } = &r.route
            {
                return View::RollbackPending {
                    switch_id: r.switch_id.to_string(),
                    request_id: r.request_id.to_string(),
                    from_profile_id: from.clone(),
                    to_profile_id: r.to.clone(),
                    timing: r.timing,
                    reason: last_error.clone(),
                };
            }
            View::Switching {
                switch_id: r.switch_id.to_string(),
                target_profile_id: r.to.clone(),
                phase,
            }
        }
    }
}

impl AccountSwitchRuntime {
    pub fn install(self, service: &SessionCommandService) {
        let runtime = service.core.accounts.get_or_init(|| self);
        if let Some(hub) = &runtime.hub {
            let weak = Arc::downgrade(&service.core);
            let searches = Arc::downgrade(&service.searches);
            hub.install_quota_listener(move |key, turn| {
                let (Some(core), Some(searches)) = (weak.upgrade(), searches.upgrade()) else {
                    return;
                };
                if core.fork_stop.is_cancelled() {
                    return;
                }
                let tasks = core.switch_tasks.clone();
                tasks.spawn(async move {
                    let service = SessionCommandService { core, searches };
                    service.notify_turn_stalled_on_quota(&key, &turn).await;
                });
            });
        }
    }
}

impl SessionCommandService {
    #[cfg(feature = "test-support")]
    pub async fn hold_account_backup_for_test(&self) -> Option<impl Drop + use<>> {
        Some(
            self.core
                .accounts
                .get()?
                .backup_barrier
                .clone()
                .lock_owned()
                .await,
        )
    }
    /// Called under the command lock when another driver owns execution.
    /// Only idle admission and superseding a pending turn need the driver itself.
    pub(crate) async fn concurrent_switch(
        &self,
        key: &SessionLogKey,
        call: &SessionAccountSwitchRequest,
    ) -> Option<std::ops::ControlFlow<Outcome>> {
        use std::ops::ControlFlow::{Break, Continue};
        use switchboard_session_calls::session_account::AccountSwitchPhase;

        let runtime = self.core.accounts.get()?;
        let addr = address(key)?;
        let id = call.request_id.parse().ok()?;
        let target = call.target_profile_id.as_deref();
        let mut db = runtime.store.lock().await;
        if let Some(answer) = db
            .account_switch_receipt(key.as_str(), &id, target, call.timing)
            .await
            .ok()?
        {
            return Some(Break(answer));
        }
        let prior = db.account_switch_state(&addr).await.ok()?;
        let Some((current, phase)) = prior.active() else {
            return Some(Continue(()));
        };
        if current.request_id == id {
            return Some(Break(
                if target != Some(current.to.as_str()) || call.timing != current.timing {
                    Outcome::Refused {
                        code: Code::RequestIdConflict,
                    }
                } else {
                    Outcome::Accepted {
                        switch_id: current.switch_id.to_string(),
                        phase,
                        warnings: current.warnings.clone(),
                    }
                },
            ));
        }
        if matches!(prior, State::PendingAtTurnEnd(_))
            && call.timing == Timing::CancelActiveTurnAndContinue
        {
            return Some(Continue(()));
        }
        let code = if phase == AccountSwitchPhase::RollbackPending {
            Code::RollbackPending
        } else {
            Code::SwitchAlreadyInProgress
        };
        db.save_switch_refusal(
            key.as_str(),
            &id,
            (target, call.timing),
            &self.core.mint().parse().ok()?,
            code,
            self.core.clock.utc_now().timestamp_millis(),
        )
        .await
        .ok()?;
        Some(Break(Outcome::Refused { code }))
    }

    pub(crate) async fn submit_switch(
        &self,
        key: &SessionLogKey,
        call: SessionAccountSwitchRequest,
        fence: ReleaseFence,
        order: Admission,
    ) -> Option<Outcome> {
        let runtime = self.core.accounts.get()?;
        let addr = address(key)?;
        let id = call.request_id.parse().ok()?;
        let target = call.target_profile_id.as_deref();
        let mut db = runtime.store.lock().await;
        if let Some(outcome) = db
            .account_switch_receipt(key.as_str(), &id, target, call.timing)
            .await
            .ok()?
        {
            return Some(outcome);
        }
        let prior = db.account_switch_state(&addr).await.ok()?;
        drop(db);
        if let Some((r, _)) = prior.active()
            && r.request_id == id
        {
            if target != Some(r.to.as_str()) || call.timing != r.timing {
                return Some(Outcome::Refused {
                    code: Code::RequestIdConflict,
                });
            }
            let request = r.clone();
            return self
                .drive_switch(
                    key,
                    order,
                    prior,
                    Event::SwitchRequested {
                        request,
                        turn: TurnActivity::Idle,
                        driver_authorized: self.core.gate.holds(&fence),
                    },
                )
                .await;
        }
        let (options, active_turn) = self.account_options_with_turn(key).await?;
        let refusal = if let Some(code) = options.unavailable_reason {
            Some(code)
        } else if let Some(target) = target {
            match options.accounts.iter().find(|row| row.profile_id == target) {
                None => Some(Code::ProfileNotFound),
                Some(row) if row.is_current => Some(Code::AlreadyOnProfile),
                Some(row)
                    if matches!(
                        row.eligibility,
                        Eligibility::Disabled | Eligibility::AuthRequired
                    ) =>
                {
                    Some(Code::ProfileNotEligible)
                }
                _ => None,
            }
        } else {
            Some(Code::TargetRequiredUntilProxyV2)
        };
        if let Some(code) = refusal {
            runtime
                .store
                .lock()
                .await
                .save_switch_refusal(
                    key.as_str(),
                    &id,
                    (target, call.timing),
                    &self.core.mint().parse().ok()?,
                    code,
                    self.core.clock.utc_now().timestamp_millis(),
                )
                .await
                .ok()?;
            return Some(Outcome::Refused { code });
        }
        let selected = options
            .accounts
            .into_iter()
            .find(|row| Some(row.profile_id.as_str()) == target)?;
        let mut warnings = vec![];
        if selected.quota_summary.as_ref().is_none_or(|q| q.stale) {
            warnings.push(Warning::QuotaReadingStale);
        }
        match selected.eligibility {
            Eligibility::FloorProtected => {
                let q = selected.quota_summary.as_ref()?;
                warnings.push(Warning::BelowWeeklyFloor {
                    remaining_basis_points: q.remaining_basis_points,
                    floor_basis_points: q.floor_basis_points?,
                });
            }
            Eligibility::Exhausted { reset_at_ms } => {
                warnings.push(Warning::QuotaExhausted { reset_at_ms })
            }
            Eligibility::Cooldown { until_ms } => {
                warnings.push(Warning::AccountInCooldown { until_ms })
            }
            _ => {}
        }
        let route = match options.routing_mode {
            Mode::AntigravityIsolated => Route::Antigravity {
                from: options.current_profile_id?,
            },
            Mode::ProxyV1Affinity => Route::Proxy {
                from: options.current_profile_id,
            },
            Mode::SingleAccountDirect => return None,
        };
        let request = SwitchRequest {
            request_id: id,
            switch_id: self.core.mint().parse().ok()?,
            route,
            to: selected.profile_id,
            to_label: selected.label,
            warnings,
            timing: call.timing,
        };
        let turn = if options.turn_stalled_on_quota {
            TurnActivity::Stalled
        } else if options.turn_active {
            TurnActivity::Active
        } else {
            TurnActivity::Idle
        };
        let authorized = self.core.gate.holds(&fence);
        if authorized
            && turn == TurnActivity::Active
            && call.timing == Timing::AtTurnEnd
            && prior == State::Idle
        {
            runtime.waiting.lock().await.insert(
                key.clone(),
                PendingTurn {
                    id: active_turn?,
                    authority: crate::queued_authority::queued_authority(&fence),
                },
            );
        }
        self.drive_switch(
            key,
            order,
            prior,
            Event::SwitchRequested {
                request,
                turn,
                driver_authorized: authorized,
            },
        )
        .await
    }

    async fn notify_turn_stalled_on_quota(
        &self,
        key: &SessionLogKey,
        turn: &switchboard_session_payloads::TurnId,
    ) {
        let Some(runtime) = self.core.accounts.get() else {
            return;
        };
        let Some(addr) = address(key) else { return };
        let execution = self.core.switch_execution(key);
        let _driver = execution.lock().await;
        let order = self.core.owner(key).lock_owned().await;
        if runtime
            .waiting
            .lock()
            .await
            .get(key)
            .is_none_or(|pending| &pending.id != turn)
        {
            return;
        }
        let Some(live) = self.core.agent.live_state(key).await else {
            return;
        };
        if !matches!(&live.turn,crate::AgentTurn::Running(active) if active==turn)
            || !runtime
                .hub
                .as_ref()
                .is_some_and(|hub| hub.turn_stalled_on_quota(key, turn))
        {
            return;
        }
        let state = runtime.store.lock().await.account_switch_state(&addr).await;
        if let Ok(s @ State::PendingAtTurnEnd(_)) = state {
            self.drive_switch(key, order, s, Event::TurnStalledWhilePending)
                .await;
        }
    }

    pub(crate) async fn recheck_pending_switch_after_lag(&self, key: &SessionLogKey) {
        let Some(runtime) = self.core.accounts.get() else {
            return;
        };
        let Some(watched) = runtime
            .waiting
            .lock()
            .await
            .get(key)
            .map(|pending| pending.id.clone())
        else {
            return;
        };
        if !matches!(self.core.agent.live_state(key).await.map(|s|s.turn), Some(crate::AgentTurn::Running(active)) if active == watched)
        {
            self.complete_pending_switch(key, &watched).await;
            self.dispatch_waiting(key).await;
        }
    }

    pub(crate) async fn complete_pending_switch(
        &self,
        key: &SessionLogKey,
        turn: &switchboard_session_payloads::TurnId,
    ) {
        let Some(runtime) = self.core.accounts.get() else {
            return;
        };
        // A turn can end while admission is still reading its live snapshot.
        // Wait for that decision before testing whether the turn was registered.
        {
            let owner = self.core.owner(key);
            let _order = owner.lock().await;
            if !runtime.waiting.lock().await.contains_key(key) {
                return;
            }
        }
        let execution = self.core.switch_execution(key);
        let _driver = execution.lock().await;
        let order = self.core.owner(key).lock_owned().await;
        let authority = {
            let mut waiting = runtime.waiting.lock().await;
            let std::collections::btree_map::Entry::Occupied(entry) = waiting.entry(key.clone())
            else {
                return;
            };
            if &entry.get().id != turn {
                return;
            }
            entry.remove().authority
        };
        let Some(addr) = address(key) else { return };
        let state = runtime.store.lock().await.account_switch_state(&addr).await;
        if let Ok(s @ State::PendingAtTurnEnd(_)) = state {
            self.drive_switch(
                key,
                order,
                s,
                Event::TurnEnded {
                    driver_still_authorized: matches!(
                        self.core.gate.waiting_permission(&authority),
                        switchboard_session_read_service::WaitingPermission::Deliver
                    ),
                },
            )
            .await;
        }
    }

    pub async fn recover_switches(self, stop: CancellationToken) {
        let Some(runtime) = self.core.accounts.get() else {
            return;
        };
        loop {
            let changes = runtime.store.lock().await.next_commit();
            let entries = runtime.store.lock().await.active_account_switches().await;
            let Ok(keys) = entries else {
                tracing::warn!("could not read active account switches, retrying");
                tokio::select! {()=stop.cancelled()=>return,()=self.core.clock.sleep_for(Duration::from_secs(5))=>continue}
            };
            let mut retry = false;
            for (service, endpoint, session) in keys {
                let key = SessionLogKey::for_hub_session(&service, &endpoint, &session);
                let execution = self.core.switch_execution(&key);
                let _driver = execution.lock().await;
                let guard = self.core.owner(&key).lock_owned().await;
                let Some(addr) = address(&key) else { continue };
                let Ok(state) = runtime.store.lock().await.account_switch_state(&addr).await else {
                    retry = true;
                    continue;
                };
                let event = if matches!(state, State::RollbackPending { .. }) {
                    Event::RollbackRetryTriggered
                } else if state != State::Idle
                    && !(matches!(state, State::PendingAtTurnEnd(_))
                        && runtime.waiting.lock().await.contains_key(&key))
                {
                    Event::RouterRestarted
                } else {
                    continue;
                };
                let result = self.drive_switch(&key, guard, state, event).await;
                retry |= matches!(result, None | Some(Outcome::RollbackPending { .. }));

                self.dispatch_waiting(&key).await;
            }
            if retry {
                tokio::select! {()=stop.cancelled()=>return,()=self.core.clock.sleep_for(Duration::from_secs(5))=>{}}
            } else {
                tokio::select! {()=stop.cancelled()=>return,()=changes=>{}}
            }
        }
    }
}

#[cfg(test)]
#[path = "rollback_test.rs"]
mod rollback_test;

#[cfg(test)]
#[path = "switch_service_test.rs"]
mod switch_service_test;
