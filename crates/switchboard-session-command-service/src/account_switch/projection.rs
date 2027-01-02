use super::{Code, Eligibility, Mode, SessionCommandService, SessionLogKey, Timing, address, view};
use codex_router_core::{provider::Provider, route_profile::WindowKind};
use codex_router_state::{
    account::AccountStatus,
    antigravity_accounts::AccountAuthState,
    quota_snapshot::{SelectorQuotaInput, SelectorQuotaWindowStatus},
    sqlite::AsyncSqliteStateStore,
};
use switchboard_session_calls::session_account::{
    AccountModelFamily as Family, SessionAccountOption, SessionAccountOptions,
    SessionAccountQuotaSummary as Quota,
};

fn millis(seconds: u64) -> Option<i64> {
    i64::try_from(seconds).ok()?.checked_mul(1000)
}

fn quota(input: &SelectorQuotaInput, floor: Option<u16>, now: u64) -> Option<Quota> {
    let points = |n: u32| u16::try_from(n).ok().filter(|v| *v <= 10000);
    if input.provider() == Provider::Claude {
        let window = input
            .window_observations()
            .iter()
            .min_by_key(|w| w.remaining_basis_points())?;
        return Some(Quota {
            remaining_basis_points: points(window.remaining_basis_points()),
            floor_basis_points: floor,
            reset_at_ms: window.reset_unix_seconds().and_then(millis),
            observed_at_ms: millis(window.observation_started_at()),
            stale: window.effective_fresh_until_unix_seconds() <= now,
            model_family: Some(Family::Claude),
            window_label: Some(
                if window.window_kind() == WindowKind::Weekly {
                    "weekly"
                } else {
                    "5h"
                }
                .into(),
            ),
        });
    }
    let window = input
        .windows()
        .iter()
        .filter(|w| w.status() != SelectorQuotaWindowStatus::Unknown)
        .min_by_key(|w| w.remaining_headroom())?;
    Some(Quota {
        remaining_basis_points: points(window.remaining_headroom().saturating_mul(100)),
        floor_basis_points: floor,
        reset_at_ms: window.reset_unix_seconds().and_then(millis),
        observed_at_ms: millis(window.observed_unix_seconds()),
        stale: window.status() == SelectorQuotaWindowStatus::Stale,
        model_family: Some(Family::OpenAi),
        window_label: Some(
            if window.limit_window_seconds() == 604800 {
                "weekly"
            } else {
                "5h"
            }
            .into(),
        ),
    })
}

async fn proxy_options(
    store: &AsyncSqliteStateStore,
    provider: Provider,
    session: &str,
    now: u64,
) -> Option<(Option<String>, Vec<SessionAccountOption>)> {
    let pin = store
        .load_session_account_affinity(provider, session)
        .await
        .ok()?;
    let current = pin
        .as_ref()
        .filter(|p| {
            p.manual_pin_set_at_unix_seconds().is_some()
                || now.saturating_sub(p.last_seen_unix_seconds()) < 4500
        })
        .and_then(|p| p.account_id())
        .map(|id| id.as_str().to_owned());
    let policies = store.list_account_routing_policies().await.ok()?;
    let band = if provider == Provider::Claude {
        "claude_messages"
    } else {
        "responses"
    };
    let inputs = store.selector_inputs_for_route_band(band, now).await.ok()?;
    let accounts = inputs
        .iter()
        .filter(|a| a.provider() == provider)
        .map(|input| {
            let floor = policies
                .iter()
                .find(|p| p.account_id() == input.account_id())
                .map(|p| p.weekly_quota_floor_basis_points().basis_points());
            let summary = quota(input, floor, now);
            let profile_id = input.account_id().as_str().to_owned();
            let weekly = input
                .window_observations()
                .iter()
                .find(|w| w.window_kind() == WindowKind::Weekly)
                .map(|w| w.remaining_basis_points())
                .or_else(|| {
                    input
                        .windows()
                        .iter()
                        .find(|w| {
                            w.limit_window_seconds() == 604800
                                && w.status() == SelectorQuotaWindowStatus::Eligible
                        })
                        .map(|w| w.remaining_headroom().saturating_mul(100))
                });
            let eligibility = if input.account_status() == AccountStatus::Disabled {
                Eligibility::Disabled
            } else if !codex_router_state::selection_projection::active_credential_is_routable(
                input,
            ) {
                Eligibility::AuthRequired
            } else if let Some(rejection) = input
                .window_rejections()
                .iter()
                .max_by_key(|w| w.rejected_at())
            {
                Eligibility::Exhausted {
                    reset_at_ms: rejection.reported_reset().and_then(millis),
                }
            } else if let Some(until_ms) = input.cooldown_until_unix_seconds().and_then(millis) {
                Eligibility::Cooldown {
                    until_ms: Some(until_ms),
                }
            } else if summary
                .as_ref()
                .is_some_and(|q| !q.stale && q.remaining_basis_points == Some(0))
            {
                Eligibility::Exhausted {
                    reset_at_ms: summary.as_ref().and_then(|q| q.reset_at_ms),
                }
            } else if weekly.zip(floor).is_some_and(|(w, f)| w <= u32::from(f)) {
                Eligibility::FloorProtected
            } else {
                Eligibility::Eligible
            };
            SessionAccountOption {
                is_current: current.as_ref() == Some(&profile_id),
                profile_id,
                label: input.account_label().to_owned(),
                eligibility,
                quota_summary: summary,
            }
        })
        .collect();
    Some((current, accounts))
}

impl SessionCommandService {
    pub(crate) async fn read_account_options(
        &self,
        key: &SessionLogKey,
    ) -> Option<SessionAccountOptions> {
        self.account_options_with_turn(key)
            .await
            .map(|(options, _)| options)
    }

    pub(super) async fn account_options_with_turn(
        &self,
        key: &SessionLogKey,
    ) -> Option<(
        SessionAccountOptions,
        Option<switchboard_session_payloads::TurnId>,
    )> {
        let runtime = self.core.accounts.get()?;
        let addr = address(key)?;
        let state = runtime
            .store
            .lock()
            .await
            .account_switch_state(&addr)
            .await
            .ok()?;
        let routing_mode = match addr.endpoint {
            "antigravity-local" => Mode::AntigravityIsolated,
            "claude-local" if runtime.proxy_claude => Mode::ProxyV1Affinity,
            "codex-local" => {
                let routed =
                    match codex_native_integration::StoredThreadCatalog::open(&runtime.codex_home)
                        .await
                    {
                        Ok(catalog) => catalog.uses_router(addr.session).await.unwrap_or(false),
                        Err(_) => false,
                    };
                if routed {
                    Mode::ProxyV1Affinity
                } else {
                    Mode::SingleAccountDirect
                }
            }
            _ => Mode::SingleAccountDirect,
        };
        let mut live = self.core.agent.live_state(key).await;
        if let Some(live) = &mut live {
            live.turn_stalled_on_quota = match &live.turn {
                crate::AgentTurn::Running(turn) if addr.endpoint == "claude-local" => runtime
                    .hub
                    .as_ref()
                    .map_or(live.turn_stalled_on_quota, |hub| {
                        hub.turn_stalled_on_quota(key, turn)
                    }),
                _ => false,
            };
        }
        let active_turn = live
            .as_ref()
            .and_then(crate::AgentLiveState::running_turn)
            .cloned();
        let mut options = SessionAccountOptions {
            routing_mode,
            current_profile_id: None,
            current_label: None,
            turn_active: active_turn.is_some(),
            turn_stalled_on_quota: live.as_ref().is_some_and(|live| live.turn_stalled_on_quota),
            switch_state: view(&state),
            accounts: vec![],
            can_switch_in_place: routing_mode != Mode::SingleAccountDirect,
            requires_single_chat_move: routing_mode == Mode::AntigravityIsolated,
            supported_timings: vec![Timing::AtTurnEnd, Timing::CancelActiveTurnAndContinue],
            unavailable_reason: None,
        };
        if routing_mode == Mode::SingleAccountDirect {
            options.supported_timings.clear();
            options.unavailable_reason = Some(Code::SingleAccountHarnessUntilProxyV2);
            return Some((options, active_turn));
        }
        let store = match AsyncSqliteStateStore::open_read_only(
            &codex_router_state::provider_proxy_database_path(&runtime.root),
        )
        .await
        {
            Ok(store) => store,
            Err(_) if routing_mode == Mode::ProxyV1Affinity => {
                options.can_switch_in_place = false;
                options.unavailable_reason = Some(Code::AffinityRebindFailed);
                options.supported_timings.clear();
                return Some((options, active_turn));
            }
            Err(_) => return None,
        };
        let (current, accounts) = if routing_mode == Mode::AntigravityIsolated {
            let pin = runtime
                .store
                .lock()
                .await
                .account_switch_pin(&addr)
                .await
                .ok()??;
            let rows = store
                .antigravity_accounts()
                .await
                .ok()?
                .into_iter()
                .map(|a| {
                    let quota_summary = self.core.agent.session_quota(key, a.account_id.uuid());
                    SessionAccountOption {
                        profile_id: a.account_id.uuid().to_string(),
                        label: a.label.as_str().to_owned(),
                        is_current: a.account_id.uuid() == pin,
                        eligibility: if a.fence.state != AccountAuthState::Valid {
                            Eligibility::AuthRequired
                        } else if let Some(q) = quota_summary
                            .as_ref()
                            .filter(|q| q.remaining_basis_points == Some(0) && !q.stale)
                        {
                            Eligibility::Exhausted {
                                reset_at_ms: q.reset_at_ms,
                            }
                        } else {
                            Eligibility::Eligible
                        },
                        quota_summary,
                    }
                })
                .collect();
            (Some(pin.to_string()), rows)
        } else {
            let provider = if addr.endpoint == "claude-local" {
                Provider::Claude
            } else {
                Provider::Openai
            };
            proxy_options(&store, provider, addr.session, self.core.now_ms() / 1000).await?
        };
        options.current_profile_id = current;
        options.current_label = accounts
            .iter()
            .find(|a| a.is_current)
            .map(|a| a.label.clone());
        options.accounts = accounts;
        Some((options, active_turn))
    }
}
