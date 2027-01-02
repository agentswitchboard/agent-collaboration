//! Effects are issued only after persisting the machine's next phase.
use super::{
    AccountStateChangedPayload, AccountSwitchRuntime, Code, Duration, Effect, Event, Outcome,
    Route, SessionCommandService, SessionLogEventPayload, SessionLogKey, State, SwitchAddress,
    SwitchRequest, Timing, address, view,
};
use crate::{
    RestoreOutcome, StopOutcome, TurnEnding,
    command_core::{AfterStop, OwnerState},
    owner_state_machine::GateEvent,
};
use acp_provider_adapters::antigravity_chat_migration::{ChatMigration, MigrationError, holders};
use codex_router_core::{ids::AccountId, provider::Provider};
use codex_router_state::sqlite::AsyncSqliteStateStore;
use uuid::Uuid;

// Eviction may remove the old worker before its turn-end notification arrives.
// A confirmed user stop takes precedence over the switch's automatic release.
fn settle_switch_stop(state: &mut OwnerState, live: Option<&crate::AgentLiveState>) {
    if matches!(state.gate.after_stop, AfterStop::Resume)
        && let Some(turn) = state.gate.stop_fence.clone()
        && live.is_none_or(|snapshot| snapshot.running_turn() != Some(&turn))
    {
        state.advance_gate(GateEvent::SettleTurnEnd(turn, TurnEnding::Cancelled));
    }
}

fn refusal(error: MigrationError) -> Code {
    match error {
        MigrationError::TargetCollision => Code::TargetCollision,
        MigrationError::DatabaseCorrupt => Code::DatabaseCorrupt,
        MigrationError::UnsafeProfilePath => Code::UnsafeProfilePath,
        MigrationError::UnsupportedMediaCasFiles => Code::UnsupportedMediaCasFiles,
        MigrationError::UnknownChatArtifact => Code::UnknownChatArtifact,
        _ => Code::BackupFailed,
    }
}

impl AccountSwitchRuntime {
    async fn migration(
        &self,
        addr: &SwitchAddress<'_>,
        request: &SwitchRequest,
    ) -> Option<(ChatMigration, Uuid, Uuid)> {
        let Route::Antigravity { from } = &request.route else {
            return None;
        };
        let source = from.parse().ok()?;
        let target = request.to.parse().ok()?;
        let store = AsyncSqliteStateStore::open_read_only(
            &codex_router_state::provider_proxy_database_path(&self.root),
        )
        .await
        .ok()?;
        let homes = store
            .antigravity_accounts()
            .await
            .ok()?
            .into_iter()
            .map(|row| (row.account_id.uuid(), row.profile_home.path().to_owned()))
            .collect();
        let migration = ChatMigration::new(
            &self.root,
            &homes,
            source,
            target,
            addr.session,
            request.switch_id.as_str().parse().ok()?,
        )
        .and_then(|migration| {
            migration.with_shared_app_data_dir(self.antigravity_shared_app_data_dir.clone())
        })
        .ok()?;
        Some((migration, source, target))
    }

    async fn rebind(
        &self,
        addr: &SwitchAddress<'_>,
        request: &SwitchRequest,
        now: u64,
        inspect: bool,
    ) -> Option<bool> {
        let provider = match addr.endpoint {
            "claude-local" if self.proxy_claude => Provider::Claude,
            "codex-local" => Provider::Openai,
            _ => return None,
        };
        let db = AsyncSqliteStateStore::open_existing_proxy(&self.root)
            .await
            .ok()?;
        let target = AccountId::new(request.to.clone()).ok()?;
        let pin = if inspect {
            db.load_session_account_affinity(provider, addr.session)
                .await
                .ok()?
        } else {
            db.force_rebind_session_account_affinity(provider, addr.session, &target, now)
                .await
                .ok()?
        };
        Some(pin.is_some_and(|row| {
            row.account_id() == Some(&target) && row.manual_pin_set_at_unix_seconds().is_some()
        }))
    }
}

impl SessionCommandService {
    pub(super) async fn drive_switch(
        &self,
        key: &SessionLogKey,
        order: super::Admission,
        state: State,
        event: Event,
    ) -> Option<Outcome> {
        EffectRunner::run(
            &SessionEffects {
                service: self,
                key,
                admission: std::sync::Mutex::new(Some(order)),
            },
            state,
            event,
        )
        .await
    }

    async fn interrupt_for_switch(
        &self,
        key: &SessionLogKey,
        turn: &switchboard_session_payloads::TurnId,
    ) -> bool {
        let owner = self.core.owner(key);
        let switch_fenced = {
            let mut state = owner.lock().await;
            if state.gate.stop_fence.is_none() && state.gate.settled_turn.as_ref() != Some(turn) {
                state.advance_gate(GateEvent::BeginStopFence(turn.clone()));
                state.advance_gate(GateEvent::ResumeQueue);
                true
            } else {
                false
            }
        };
        let outcome = self.core.agent.interrupt_turn(key, turn).await;
        match outcome {
            StopOutcome::Sent | StopOutcome::AlreadyStopping => true,
            StopOutcome::TurnAlreadyEnded => {
                if switch_fenced {
                    let live = self.core.agent.live_state(key).await;
                    let mut state = owner.lock().await;
                    if state.gate.stop_fence.as_ref() == Some(turn) {
                        settle_switch_stop(&mut state, live.as_ref());
                    }
                }
                true
            }
            StopOutcome::Unsupported | StopOutcome::Lost => {
                if switch_fenced {
                    let mut state = owner.lock().await;
                    if state.gate.stop_fence.as_ref() == Some(turn)
                        && matches!(state.gate.after_stop, AfterStop::Resume)
                    {
                        state.advance_gate(GateEvent::RollbackStopFence(None));
                        state.advance_gate(GateEvent::ResetRelease);
                    }
                }
                false
            }
        }
    }

    async fn execute_switch_step(
        &self,
        key: &SessionLogKey,
        state: &State,
        effect: Effect,
    ) -> Option<Event> {
        let runtime = self.core.accounts.get()?;
        let addr = address(key)?;
        #[cfg(feature = "test-support")]
        let _backup_guard = if effect == Effect::CreateAndVerifySha512Backup {
            Some(runtime.backup_barrier.lock().await)
        } else {
            None
        };
        let request = state.active()?.0;
        let now = self.core.clock.utc_now().timestamp_millis();
        if matches!(
            effect,
            Effect::CancelAndCloseSourceChat | Effect::RebindProxyAffinity
        ) && request.timing == Timing::CancelActiveTurnAndContinue
            && let Some(live) = self.core.agent.live_state(key).await
            && let Some(turn) = live.running_turn()
            && !self.interrupt_for_switch(key, turn).await
        {
            return Some(if effect == Effect::RebindProxyAffinity {
                Event::AffinityRebindFailed(Code::AffinityRebindFailed)
            } else {
                Event::SourceQuiesceTimedOut
            });
        }
        if matches!(
            effect,
            Effect::RebindProxyAffinity | Effect::InspectProxyPinForRestartRecovery
        ) {
            let inspect = effect == Effect::InspectProxyPinForRestartRecovery;
            let result = runtime
                .rebind(&addr, request, self.core.now_ms() / 1000, inspect)
                .await;
            return Some(match result {
                Some(true) => Event::AffinityRebound,
                Some(false) if inspect => Event::AffinityRebindFailed(Code::InterruptedByRestart),
                None if inspect => return None,
                _ => Event::AffinityRebindFailed(Code::AffinityRebindFailed),
            });
        }
        let Some((migration, from, to)) = runtime.migration(&addr, request).await else {
            return Some(match state {
                State::QuiescingSource(_) => Event::SourceQuiesceTimedOut,
                State::PreflightCollisionCheck(_) => {
                    Event::PreflightChecked(Err(Code::UnsafeProfilePath))
                }
                State::BackingUp(_) => Event::BackupFinished(Err(Code::UnsafeProfilePath)),
                State::QuiescingTargetForRollback(_) => Event::TargetQuiesceTimedOut,
                State::RollingBack(_) => {
                    Event::RollbackIoFailed("Profile unavailable. Restoration will retry.".into())
                }
                _ => Event::RouterRestarted,
            });
        };
        Some(match (effect, state) {
            (Effect::CancelAndCloseSourceChat, _) | (Effect::CloseAndPollTargetDbHolders, _) => {
                let source = matches!(state, State::QuiescingSource(_));
                let account = if source { from } else { to };
                let pinned = runtime
                    .store
                    .lock()
                    .await
                    .account_switch_pin(&addr)
                    .await
                    .ok()?;
                let closed = pinned != Some(account)
                    || router_clock::timeout(
                        self.core.clock.as_ref(),
                        Duration::from_secs(10),
                        self.core
                            .agent
                            .close_for_switch(key, self.core.mint().parse().ok()?),
                    )
                    .await
                    .unwrap_or(false);
                let clear = match migration.database(account) {
                    Ok(db) => holders::quiesce(
                        &db,
                        self.core.agent.managed_front(key, account).as_ref(),
                        self.core.clock.as_ref(),
                        Duration::from_secs(5),
                    )
                    .await
                    .unwrap_or(false),
                    Err(_) => false,
                };
                match (source, closed && clear) {
                    (true, true) => Event::SourceQuiesced,
                    (true, false) => Event::SourceQuiesceTimedOut,
                    (false, true) => Event::TargetQuiesced,
                    (false, false) => Event::TargetQuiesceTimedOut,
                }
            }
            (Effect::RunPreflightCollisionAndPathCheck, _) => {
                Event::PreflightChecked(migration.preflight().map(|_| ()).map_err(refusal))
            }
            (Effect::CreateAndVerifySha512Backup, _) => Event::BackupFinished(
                migration
                    .backup(now)
                    .await
                    .map(|journal| {
                        (
                            migration.backup_path().to_string_lossy().into_owned(),
                            journal,
                        )
                    })
                    .map_err(refusal),
            ),
            (Effect::ExecuteJournaledSingleChatMove, State::Moving(m)) => {
                let journal = m.journal.clone();
                match tokio::task::spawn_blocking(move || migration.move_chat(&journal)).await {
                    Ok(Ok(())) => Event::FilesMoved(m.journal.clone()),
                    _ => Event::MoveFailed {
                        reason: "The chat files could not be moved.".into(),
                        partial_journal: m.journal.clone(),
                    },
                }
            }
            (Effect::CommitPinAndPoolRebind, _) => {
                let committed = runtime
                    .store
                    .lock()
                    .await
                    .rebind_antigravity_pin(&addr, &request.switch_id, from, to, now)
                    .await
                    .is_ok();
                if committed && self.core.agent.rebind_pool(key, from, to) {
                    Event::PinAndPoolCommitted
                } else {
                    Event::PinCommitFailed("The account pin changed.".into())
                }
            }
            (Effect::EvictSourceAndOpenTarget, _) => {
                if matches!(
                    self.core.agent.restore_session(key).await,
                    RestoreOutcome::Restored
                ) {
                    Event::TargetLoaded
                } else {
                    Event::TargetLoadFailed("The destination could not reload this chat.".into())
                }
            }
            (Effect::ExecuteJournaledRollback, State::RollingBack(r)) => {
                let journal = r.migration.journal.clone();
                if matches!(
                    tokio::task::spawn_blocking(move || migration.rollback(&journal)).await,
                    Ok(Ok(()))
                ) && runtime
                    .store
                    .lock()
                    .await
                    .rebind_antigravity_pin(&addr, &request.switch_id, to, from, now)
                    .await
                    .is_ok()
                    && self.core.agent.rebind_pool(key, to, from)
                {
                    Event::RollbackFinished
                } else {
                    Event::RollbackIoFailed(
                        "Restoration is incomplete. The Router will retry.".into(),
                    )
                }
            }
            _ => return None,
        })
    }
}

use switchboard_session_account_switch::runner::{DispatchResult, EffectRunner, SwitchEffectsPort};
struct SessionEffects<'a> {
    admission: std::sync::Mutex<Option<super::Admission>>,
    service: &'a SessionCommandService,
    key: &'a SessionLogKey,
}
impl SwitchEffectsPort for SessionEffects<'_> {
    async fn dispatch(
        &self,
        state: &State,
        next: &State,
        submitted: Option<&SwitchRequest>,
        effects: Vec<Effect>,
    ) -> Option<DispatchResult> {
        let service = self.service;
        let key = self.key;
        let runtime = service.core.accounts.get()?;
        let addr = address(key)?;
        let mut reply = None;
        let mut follow = None;
        for effect in effects {
            let at = service.core.clock.utc_now().timestamp_millis();
            match effect {
                Effect::PersistSwitchState => {
                    reply = None;
                    runtime
                        .store
                        .lock()
                        .await
                        .persist_account_switch(&addr, state, next, at)
                        .await
                        .ok()?;
                    // Once durable, prompts see the hold. Only the switch driver stays serialized.
                    self.admission
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take();
                }
                Effect::AtomicCommitReceiptAndClearSwitch(_, outcome) => {
                    let request = state.active()?.0;
                    // Recovery may terminate directly from a persisted phase.
                    self.admission
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take();
                    if matches!(request.route, Route::Antigravity { .. })
                        && matches!(
                            state,
                            State::QuiescingSource(_)
                                | State::PreflightCollisionCheck(_)
                                | State::BackingUp(_)
                                | State::RollingBack(_)
                        )
                        && !matches!(
                            service.core.agent.restore_session(key).await,
                            RestoreOutcome::Restored
                        )
                    {
                        tracing::warn!("source chat reload unavailable after account switch");
                    }
                    let owner = service.core.owner(key);
                    let mut settlement = owner.lock().await;
                    if request.timing == Timing::CancelActiveTurnAndContinue
                        && matches!(settlement.gate.after_stop, AfterStop::Resume)
                    {
                        let live = service.core.agent.live_state(key).await;
                        settle_switch_stop(&mut settlement, live.as_ref());
                    }
                    runtime
                        .store
                        .lock()
                        .await
                        .atomic_commit_receipt_and_clear_switch(
                            &addr,
                            request,
                            &service.core.mint().parse().ok()?,
                            &outcome,
                            at,
                        )
                        .await
                        .ok()?;
                    drop(settlement);
                    if let State::OpeningTarget(moved) = state
                        && matches!(outcome, Outcome::Switched { .. })
                        && let Some((migration, _, _)) = runtime.migration(&addr, request).await
                    {
                        let journal = moved.journal.clone();
                        if !matches!(
                            tokio::task::spawn_blocking(
                                move || migration.finish_committed_move(&journal)
                            )
                            .await,
                            Ok(Ok(()))
                        ) {
                            tracing::warn!("account switch committed, backup cleanup deferred");
                        }
                    }
                    if matches!(state, State::RollingBack(_) | State::BackingUp(_))
                        && let Some((migration, _, _)) = runtime.migration(&addr, request).await
                        && !matches!(
                            tokio::task::spawn_blocking(move || migration.retain_recent_backups())
                                .await,
                            Ok(Ok(()))
                        )
                    {
                        tracing::warn!("account switch backup cleanup deferred");
                    }
                    runtime.waiting.lock().await.remove(key);
                    reply = Some(outcome);
                }
                Effect::SaveReceipt(id, Outcome::Refused { code }) => {
                    let r = state
                        .active()
                        .map(|v| v.0)
                        .filter(|r| r.request_id == id)
                        .or(submitted)?;
                    runtime
                        .store
                        .lock()
                        .await
                        .save_switch_refusal(
                            key.as_str(),
                            &id,
                            (Some(&r.to), r.timing),
                            &service.core.mint().parse().ok()?,
                            code,
                            at,
                        )
                        .await
                        .ok()?;
                    reply = Some(Outcome::Refused { code });
                }
                Effect::Reply(outcome) => return Some(DispatchResult::Return(outcome)),
                Effect::EmitAccountStateEvent => {
                    let request = if reply.is_some() {
                        state.active().map(|(r, _)| r).or(submitted)?
                    } else {
                        next.active()?.0
                    };
                    let switched = matches!(reply, Some(Outcome::Switched { .. }));
                    let current = match &request.route {
                        _ if switched || matches!(next, State::OpeningTarget(_)) => {
                            Some(request.to.clone())
                        }
                        Route::Antigravity { from } => Some(from.clone()),
                        Route::Proxy { from } => from.clone(),
                    };
                    let payload = AccountStateChangedPayload {
                        current_profile_id: current,
                        current_label: switched.then(|| request.to_label.clone()),
                        switch_state: view(next),
                        terminal_outcome: reply.clone(),
                    };
                    service
                        .core
                        .save(
                            key,
                            request.request_id.as_str(),
                            vec![SessionLogEventPayload::AccountStateChanged {
                                payload: Box::new(payload.clone()),
                            }],
                        )
                        .await
                        .ok()?;
                    if let Some(hub) = &runtime.hub
                        && hub.publish_account_change(key, payload).await.is_err()
                    {
                        tracing::warn!("session account event could not be mirrored");
                    }
                }
                Effect::AppendTimelineNotice => {
                    use switchboard_session_payloads::{Item, ItemBody, SessionBody};
                    let message = match &reply {
                        Some(Outcome::Switched { to_label, .. }) => {
                            format!("Switched this session to {to_label}.")
                        }
                        Some(Outcome::RolledBack { .. }) => "Restored the original account.".into(),
                        _ => continue,
                    };
                    let place = service
                        .core
                        .writer
                        .next_item_place(key)
                        .await
                        .ok()?
                        .unwrap_or(switchboard_session_log::FIRST_ITEM_PLACE);
                    let item = Item {
                        id: service.core.mint().parse().ok()?,
                        turn: None,
                        order: place.into(),
                        first_seen_at_ms: service.core.now_ms().try_into().ok()?,
                        body: ItemBody::Session {
                            body: SessionBody::Notice { text: message },
                        },
                    };
                    service
                        .core
                        .save(
                            key,
                            state.active()?.0.request_id.as_str(),
                            vec![SessionLogEventPayload::ItemFinished { item }],
                        )
                        .await
                        .ok()?;
                }
                Effect::ReleaseHeldPromptsAndRescanWakes => service.core.report_wait(key, None),
                Effect::ScheduleRollbackRetry => {}
                Effect::SaveReceipt(_, _) => return None,
                other => follow = Some(service.execute_switch_step(key, next, other).await?),
            }
        }

        Some(match (follow, reply) {
            (Some(step), _) => DispatchResult::Follow(step),
            (_, Some(answer)) => DispatchResult::Return(answer),
            _ => DispatchResult::Waiting,
        })
    }
}
