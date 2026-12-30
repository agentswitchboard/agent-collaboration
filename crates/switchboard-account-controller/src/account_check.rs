//! One look at an account before it is chosen or shown: its program, its login and its usage.
use super::{
    AccountAdapterRegistry, AccountController, AccountProfileStorePort, AccountRouterHookPort,
    AdapterPortError, CachedRuntime, ControllerError, PrincipalHealth, ProbePurpose,
    ProfileAdminStatus, ProfileQuotaHealth, RuntimeStatus, SelectionCandidate, SelectionError,
    SessionPinStorePort, WaitEnd, quota_refresh::KnownUsage,
};
use std::{collections::BTreeMap, sync::Arc};
use switchboard_account_contracts::{AccountProfile, AccountProfileId};
use switchboard_account_machines::QuotaRunRateEstimate;

impl<
    Store: AccountProfileStorePort,
    Pins: SessionPinStorePort,
    Hooks: AccountRouterHookPort,
    Adapters: AccountAdapterRegistry,
> AccountController<Store, Pins, Hooks, Adapters>
{
    pub(super) async fn probe_candidate(
        &self,
        profile: AccountProfile,
        now: i64,
        waiting: Arc<tokio::sync::Notify>,
        purpose: ProbePurpose,
    ) -> Result<SelectionCandidate, ControllerError> {
        let id = profile.profile_id;
        let end = match purpose {
            ProbePurpose::Observation => WaitEnd::UntilFree,
            ProbePurpose::Create | ProbePurpose::Pinned(_) | ProbePurpose::ClaudeUsageReport => {
                WaitEnd::OneMinute
            }
        };
        // An administratively closed profile may already have no runtime.
        // Its absence must not prevent a healthy sibling from serving.
        let runtime = if matches!(
            profile.admin_status,
            ProfileAdminStatus::Disabled | ProfileAdminStatus::Retired
        ) {
            None
        } else {
            match self
                .adapters
                .observe_profile_wait(
                    id,
                    waiting.clone(),
                    end,
                    self.adapters.runtime_status(&profile),
                )
                .await
            {
                Err(AdapterPortError::Busy(labels)) => {
                    return Err(SelectionError::Busy(labels).into());
                }
                result => result.ok(),
            }
        };
        let mut runtime = runtime.unwrap_or(RuntimeStatus {
            principal: PrincipalHealth::Unavailable,
            runtime_alive: false,
            cooldown_until_ms: None,
        });
        runtime.principal = self.observe_login(&profile, runtime.principal).await?;
        let observed_at_ms = self.now();
        let mut known = self.known_usage(id)?;
        if runtime.principal == PrincipalHealth::Authenticated
            && runtime.runtime_alive
            && self.reads_before(&profile, &known, purpose)?
        {
            // Another read may run already. Its answer is not here yet.
            let claim = self.claim_read(id)?;
            if let Some(_claim) = claim {
                let read = self
                    .adapters
                    .observe_profile_wait(id, waiting, end, self.read_account_quota(&profile))
                    .await;
                if let Err(AdapterPortError::Busy(labels)) = read {
                    return Err(SelectionError::Busy(labels).into());
                }
                self.keep_read(id, known.generation, read)?;
            }
            known = self.known_usage(id)?;
        }
        let run_rate = match &known.quota {
            Some(quota) => self.run_rates(id, quota, now).await?,
            None => BTreeMap::new(),
        };
        let cached = CachedRuntime {
            observed_at_ms,
            status: runtime,
            run_rate,
        };
        let stale = self.is_old(&known);
        let mut candidate = cached.candidate(profile, known);
        candidate.quota_unavailable |= stale && candidate.weekly_floor().is_some();
        self.apply_login_refusal(&mut candidate)?;
        self.runtime
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?
            .insert(id, cached);
        Ok(candidate)
    }

    /// Whether this look needs a read first. Usage that was never read always does. A choice
    /// also reads again where an old or failed read would decide it: a floor cannot be kept
    /// on an old number, and nothing else would read an account that gets no work.
    fn reads_before(
        &self,
        profile: &AccountProfile,
        known: &KnownUsage,
        purpose: ProbePurpose,
    ) -> Result<bool, ControllerError> {
        let paused = self
            .reads
            .lock()
            .map_err(|_| AdapterPortError::Unavailable)?
            .is_paused(
                profile.profile_id,
                profile.harness,
                self.clock.monotonic_now(),
            );
        let chosen_now = purpose == ProbePurpose::Create;
        let has_floor = switchboard_account_machines::weekly_floor_of(
            profile.auth_method,
            profile.weekly_quota_floor_bps,
        )
        .is_some();
        if chosen_now && has_floor {
            return Ok(known.read_failed || self.is_old(known));
        }
        Ok(match (&known.quota, known.read_failed) {
            (None, false) => true,
            (None, true) => !paused,
            (Some(_), failed) => chosen_now && failed && !paused,
        })
    }

    /// Whether the numbers are older than what a choice may count on.
    fn is_old(&self, known: &KnownUsage) -> bool {
        let now = self.now();
        !known
            .numbers_at_ms
            .is_some_and(|at| self.estimator.is_fresh(now, at))
            || known.quota.as_ref().is_some_and(|quota| {
                quota
                    .windows
                    .iter()
                    .any(|window| window.resets_at_ms.is_some_and(|reset| reset <= now))
            })
    }

    async fn run_rates(
        &self,
        id: AccountProfileId,
        quota: &ProfileQuotaHealth,
        now: i64,
    ) -> Result<BTreeMap<u32, QuotaRunRateEstimate>, ControllerError> {
        let mut rates = BTreeMap::new();
        for window in &quota.windows {
            if let Some(reset) = window.resets_at_ms {
                let span = self
                    .store
                    .load_run_rate_span(id, window.window_minutes, reset, now)
                    .await?;
                rates.insert(window.window_minutes, self.estimator.estimate(now, span));
            }
        }
        Ok(rates)
    }
}
