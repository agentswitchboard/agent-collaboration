//! The Claude accounts' doors: a worker's launch under its account and its confirmation or
//! failure, and which sessions may dispatch on it. The Host only forwards these calls.
use crate::{
    ClaudeAccountAdapter, ClaudeAdapterError as Error, ClaudeCliPort, ClaudeDoorLifecycleOwner,
    ClaudeLaunchSpec, parse_claude_usage_update_rate_limit,
};
use router_clock::RuntimeClock;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, DoorEpoch, ExhaustionScope, LaunchMode,
    PersonId, ProfileQuotaHealth, QuotaUpdateKind,
};
use switchboard_account_machines::{DoorAvailability, RuntimeState};
use workspace_ids::{MachineId, SessionRef};

/// One profile's observed quota with what it reaches: the pool whose exhaustion it
/// can cause, the model limit it names, and the sessions an exhaustion notice goes to.
pub struct ClaudeQuotaReport<'a> {
    pub scope: ExhaustionScope,
    pub profile_id: AccountProfileId,
    pub health: ProfileQuotaHealth,
    pub kind: QuotaUpdateKind,
    pub is_load_bearing: bool,
    pub limit_id: Option<&'a str>,
    pub affected_sessions: &'a [SessionRef],
}

/// Where a running Claude worker's usage reports go: the account controller,
/// acting for the person the worker runs for, on this machine.
pub trait ClaudeQuotaSink: Sync {
    type Error: From<Error> + Send;
    fn machine_id(&self) -> &MachineId;
    fn load_profile(
        &self,
        id: AccountProfileId,
    ) -> impl Future<Output = Result<Option<AccountProfile>, Self::Error>> + Send;
    fn observe(
        &self,
        report: ClaudeQuotaReport<'_>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

pub struct ClaudeSessionCoordinator<C> {
    adapter: ClaudeAccountAdapter<C>,
    clock: Arc<dyn RuntimeClock>,
    lifecycle: Arc<Mutex<ClaudeDoorLifecycleOwner>>,
}

impl<C> ClaudeSessionCoordinator<C>
where
    C: ClaudeCliPort,
{
    pub fn new(
        adapter: ClaudeAccountAdapter<C>,
        clock: Arc<dyn RuntimeClock>,
        crash_backoff: Duration,
    ) -> Self {
        Self {
            adapter,
            lifecycle: Arc::new(Mutex::new(ClaudeDoorLifecycleOwner::new(
                clock.clone(),
                crash_backoff,
            ))),
            clock,
        }
    }

    pub fn adapter(&self) -> &ClaudeAccountAdapter<C> {
        &self.adapter
    }

    /// The lifecycle as the managed pool fences sessions and workers through it.
    pub fn fences(&self) -> Arc<dyn switchboard_account_contracts::SessionLoadFences> {
        Arc::new(crate::ClaudeLifecycleFences(self.lifecycle.clone()))
    }

    fn lifecycle(&self) -> Result<MutexGuard<'_, ClaudeDoorLifecycleOwner>, Error> {
        self.lifecycle.lock().map_err(|_| Error::DoorUnavailable)
    }

    /// The worker an account needs when none is running for it. It has no session yet, and
    /// its door waits in Starting until `confirm_worker_ready`. When its specification
    /// cannot be built, the door fails at once.
    pub async fn prepare_worker_launch(
        &self,
        profile: &AccountProfile,
        requester: &PersonId,
    ) -> Result<ClaudeLaunchSpec, Error> {
        if !managed_claude(profile) {
            return Err(Error::WrongHarness);
        }
        let home = self
            .adapter
            .prepare_for_requester(profile, requester)
            .await?;
        let epoch = self.lifecycle()?.prepare_startup_door(&home)?;
        let launch = self
            .adapter
            .launch_for_prepared_home(profile, &home, epoch, LaunchMode::Create)
            .await;
        if launch.is_err() {
            self.lifecycle()?
                .on_door_crashed(profile.profile_id, epoch)?;
        }
        launch
    }

    /// Every session a Claude worker holds or is starting, across profiles: who an
    /// exhaustion found while creating a session must reach.
    pub fn active_sessions(&self) -> Result<Vec<SessionRef>, Error> {
        Ok(self.lifecycle()?.active_sessions())
    }

    /// The worker initialized under this specification.
    pub fn confirm_worker_ready(&self, spec: &ClaudeLaunchSpec) -> Result<(), Error> {
        self.lifecycle()?.confirm_startup_door(spec)
    }

    pub fn on_door_crashed(&self, id: AccountProfileId, epoch: DoorEpoch) -> Result<(), Error> {
        self.lifecycle()?.on_door_crashed(id, epoch)
    }

    pub fn validate_prompt_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        self.lifecycle()?
            .validate_prompt_dispatch(session, id, epoch)
    }

    pub fn validate_warm_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
    ) -> Result<(), Error> {
        self.lifecycle()?.validate_warm_dispatch(session, id)
    }

    /// What selection may assume about this profile's door now.
    pub fn door_availability(&self, id: AccountProfileId) -> Result<DoorAvailability, Error> {
        Ok(self.lifecycle()?.door_availability(id))
    }

    pub fn door_state(&self, id: AccountProfileId) -> Result<Option<RuntimeState>, Error> {
        Ok(self.lifecycle()?.door_state(id))
    }

    /// The reporter and every active session on this machine whose profile draws on
    /// the same owner's pool, each once, in a stable order.
    async fn sessions_in_scope<S: ClaudeQuotaSink>(
        &self,
        sink: &S,
        scope: &ExhaustionScope,
        reporter: &SessionRef,
    ) -> Result<Vec<SessionRef>, S::Error> {
        let held = self.lifecycle()?.active_sessions_by_profile();
        let mut affected = BTreeSet::from([reporter.clone()]);
        for (id, sessions) in held {
            let in_scope = sink
                .load_profile(id)
                .await?
                .is_some_and(|p| managed_claude(&p) && p.owner_person_id == scope.owner_person_id);
            if in_scope {
                affected.extend(
                    sessions
                        .into_iter()
                        .filter(|session| session.machine_id == scope.machine_id),
                );
            }
        }
        Ok(affected.into_iter().collect())
    }

    /// One usage report from `reporter`, a session running under `id`. Only a report
    /// that carries a rate-limit status changes the profile's health. Its pool is the
    /// owner's Claude pool on this machine. A model-scoped rejection names
    /// that model's limit; and the sessions it reaches are the reporter and every
    /// session held under any profile of that pool: the last profile to run out
    /// exhausts the pool for sessions on the ones that ran out before it.
    pub async fn observe_usage_update<S: ClaudeQuotaSink>(
        &self,
        sink: &S,
        id: AccountProfileId,
        reporter: &SessionRef,
        usage_json: &str,
    ) -> Result<(), S::Error> {
        let observed_at_ms = self.clock.utc_now().timestamp_millis();
        let Some(health) = parse_claude_usage_update_rate_limit(usage_json, observed_at_ms)? else {
            return Ok(());
        };
        let profile = sink
            .load_profile(id)
            .await?
            .filter(managed_claude)
            .ok_or(Error::WrongHarness)?;
        let limit_id = rejected_model_limit(&health);
        let scope = ExhaustionScope {
            machine_id: sink.machine_id().clone(),
            harness: AccountHarnessKind::Claude,
            owner_person_id: profile.owner_person_id,
        };
        let affected = self.sessions_in_scope(sink, &scope, reporter).await?;
        sink.observe(ClaudeQuotaReport {
            scope,
            profile_id: id,
            health,
            kind: QuotaUpdateKind::SparseIncremental,
            is_load_bearing: true,
            limit_id,
            affected_sessions: &affected,
        })
        .await
    }
}

/// All of this person's Claude profiles on one machine share a pool.
#[must_use]
pub fn claude_owner_scope(machine_id: MachineId, owner: &PersonId) -> ExhaustionScope {
    ExhaustionScope {
        machine_id,
        harness: AccountHarnessKind::Claude,
        owner_person_id: owner.clone(),
    }
}

fn managed_claude(profile: &AccountProfile) -> bool {
    profile.harness == AccountHarnessKind::Claude
}

/// The one model limit a model-scoped rejection exhausted, when the report blocks
/// nothing profile-wide.
fn rejected_model_limit(health: &ProfileQuotaHealth) -> Option<&'static str> {
    let profile_wide = health.ordinary_usage_allowed == Some(false)
        || health.rate_limit_reached_type.is_some()
        || !health.windows.is_empty();
    if profile_wide {
        return None;
    }
    health
        .buckets
        .values()
        .filter(|bucket| bucket.exhausted())
        .find_map(|bucket| crate::claude_model_limit_named(&bucket.limit_id))
}

#[cfg(test)]
#[path = "session_coordinator_test.rs"]
mod tests;
