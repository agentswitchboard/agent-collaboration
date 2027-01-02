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

struct PendingTurn {
    id: switchboard_session_payloads::TurnId,
    fence: ReleaseFence,
}

pub struct AccountSwitchRuntime {
    hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
    root: PathBuf,
    codex_home: PathBuf,
    proxy_claude: bool,
    store: Arc<Mutex<dyn SwitchReceiptPort>>,
    waiting: Mutex<BTreeMap<SessionLogKey, PendingTurn>>,
}

impl AccountSwitchRuntime {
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
            root,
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
            if let State::RollbackPending { last_error, .. } = state
                && let Route::Antigravity { from } = &r.route
            {
                return View::RollbackPending {
                    switch_id: r.switch_id.to_string(),
                    request_id: r.request_id.to_string(),
                    from_profile_id: from.clone(),
                    to_profile_id: r.to.clone(),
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
    pub(crate) async fn submit_switch(
        &self,
        key: &SessionLogKey,
        call: SessionAccountSwitchRequest,
        fence: ReleaseFence,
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
                    fence,
                },
            );
        }
        self.drive_switch(
            key,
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
        let owner = self.core.owner(key);
        let _order = owner.lock().await;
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
            self.drive_switch(key, s, Event::TurnStalledWhilePending)
                .await;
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
        let fence = {
            let mut waiting = runtime.waiting.lock().await;
            let std::collections::btree_map::Entry::Occupied(entry) = waiting.entry(key.clone())
            else {
                return;
            };
            if &entry.get().id != turn {
                return;
            }
            entry.remove().fence
        };
        let Some(addr) = address(key) else { return };
        let state = runtime.store.lock().await.account_switch_state(&addr).await;
        if let Ok(s @ State::PendingAtTurnEnd(_)) = state {
            self.drive_switch(
                key,
                s,
                Event::TurnEnded {
                    driver_still_authorized: self.core.gate.holds(&fence),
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
                let owner = self.core.owner(&key);
                let guard = owner.lock().await;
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
                let result = self.drive_switch(&key, state, event).await;
                retry |= matches!(result, None | Some(Outcome::RollbackPending { .. }));
                drop(guard);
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
