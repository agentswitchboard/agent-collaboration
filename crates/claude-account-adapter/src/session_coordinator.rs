//! One Claude session launch from start to finish: the profile's home, its door
//! epoch, the launch specification, and then the worker's confirmation or failure.
//! The Host only forwards these calls; it never sequences them itself.
use crate::{
    ClaudeAccountAdapter, ClaudeAdapterError as Error, ClaudeCliPort, ClaudeDoorLifecycleOwner,
    ClaudeEpochLivenessHandle, ClaudeLaunchSpec, ClaudeSessionFences, parse_claude_rate_limit_info,
    parse_claude_usage_update_rate_limit,
};
use router_clock::RuntimeClock;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use switchboard_account_contracts::{
    AccountCredentialCustodyPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    CredentialClass, DoorEpoch, ExhaustionScope, LaunchMode, PersonId, ProfileAdminStatus,
    ProfileHomeKind, ProfileQuotaHealth, QuotaUpdateKind,
};
use switchboard_account_machines::{DoorAvailability, RuntimeState};
use workspace_ids::{MachineId, SessionRef};

/// The account controller's operations for one request: one requester, one harness
/// scope. The coordinator sequences them; it never opens a store of its own.
pub trait ClaudeSessionPool: Sync {
    /// A selection for a session that does not exist yet, settled once.
    type Pending: Send;
    type Guard: Send;
    type Error: From<Error> + Send;
    fn harness(&self) -> AccountHarnessKind;
    fn requester(&self) -> &PersonId;
    fn select_new(
        &self,
        session: &SessionRef,
        previous: Option<AccountProfileId>,
    ) -> impl Future<Output = Result<(AccountProfileId, Self::Guard), Self::Error>> + Send;
    fn acquire_pin(
        &self,
        session: &SessionRef,
    ) -> impl Future<Output = Result<(AccountProfileId, Self::Guard), Self::Error>> + Send;
    fn load_profile(
        &self,
        id: AccountProfileId,
    ) -> impl Future<Output = Result<Option<AccountProfile>, Self::Error>> + Send;
    fn observe_quota(
        &self,
        id: AccountProfileId,
        health: ProfileQuotaHealth,
        kind: QuotaUpdateKind,
        is_load_bearing: bool,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
    /// The profile a session the harness has not named yet will be created under.
    fn select_for_create(
        &self,
    ) -> impl Future<Output = Result<(AccountProfileId, Self::Pending), Self::Error>> + Send;
    /// Durably pin a session just created on the selected profile's worker, spending
    /// the selection: the profile it selected, and the session's active load.
    fn pin_created(
        &self,
        session: &SessionRef,
        pending: Self::Pending,
    ) -> impl Future<Output = Result<(AccountProfileId, Self::Guard), Self::Error>> + Send;
}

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

/// A pinned profile with its prepared, not yet confirmed, launch specification.
pub type PreparedClaudeSession<G> = (AccountProfileId, ClaudeLaunchSpec, G);

pub struct ClaudeSessionCoordinator<C, V> {
    adapter: ClaudeAccountAdapter<C, V>,
    clock: Arc<dyn RuntimeClock>,
    lifecycle: Arc<Mutex<ClaudeDoorLifecycleOwner>>,
}

impl<C, V> ClaudeSessionCoordinator<C, V>
where
    C: ClaudeCliPort,
    V: AccountCredentialCustodyPort + Send + Sync,
{
    pub fn new(
        adapter: ClaudeAccountAdapter<C, V>,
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

    pub fn adapter(&self) -> &ClaudeAccountAdapter<C, V> {
        &self.adapter
    }

    /// The lifecycle as the managed pool fences sessions and workers through it.
    pub fn fences(&self) -> Arc<dyn ClaudeSessionFences> {
        self.lifecycle.clone()
    }

    fn lifecycle(&self) -> Result<MutexGuard<'_, ClaudeDoorLifecycleOwner>, Error> {
        self.lifecycle.lock().map_err(|_| Error::DoorUnavailable)
    }

    /// Phase one: the profile's door and the session's specification, with the
    /// session waiting on its epoch. The specification authorizes nothing until
    /// `confirm_launch` succeeds. If the specification cannot be built, the
    /// waiting session is failed at once so no door stays half-started.
    pub async fn prepare_launch(
        &self,
        profile: &AccountProfile,
        requester: &PersonId,
        session: &SessionRef,
        mode: LaunchMode,
    ) -> Result<ClaudeLaunchSpec, Error> {
        let home = self.adapter.prepare_door(profile).await?;
        let epoch = self
            .lifecycle()?
            .prepare_session_door(&home, session, &mode)?;
        match self
            .adapter
            .launch_spec_for_requester(profile, requester, epoch, mode)
            .await
        {
            Ok(spec) => Ok(spec),
            Err(error) => {
                self.lifecycle()?
                    .fail_door_start(session, profile.profile_id, epoch)?;
                Err(error)
            }
        }
    }

    /// The Claude worker the Host starts at boot runs under one profile the owner
    /// may use: their own personal profiles first, then commercial ones, each in
    /// creation order. The first whose specification builds wins; its door waits in
    /// Starting until `confirm_startup_launch`. A candidate whose specification
    /// cannot be built has its door failed before the next is tried. `None` of them
    /// usable is a refusal, never a launch on the ambient environment.
    pub async fn prepare_startup_launch(
        &self,
        profiles: &[AccountProfile],
        owner: &PersonId,
    ) -> Result<ClaudeLaunchSpec, Error> {
        let mut candidates: Vec<&AccountProfile> = profiles
            .iter()
            .filter(|profile| startup_candidate(profile, owner))
            .collect();
        candidates.sort_by_key(|profile| {
            (
                !matches!(profile.credential, CredentialClass::Personal { .. }),
                profile.created_at_ms,
                profile.profile_id,
            )
        });
        let mut refusal = Error::NoEligibleProfile;
        for profile in candidates {
            match self.prepare_profile_worker(profile, owner).await {
                Ok(spec) => return Ok(spec),
                Err(error) => refusal = error,
            }
        }
        Err(refusal)
    }

    /// A worker for one profile before any session exists in it: a starting or
    /// ready door for its home is reused, otherwise a new epoch starts. A
    /// specification that cannot be built fails the door at once.
    async fn prepare_profile_worker(
        &self,
        profile: &AccountProfile,
        requester: &PersonId,
    ) -> Result<ClaudeLaunchSpec, Error> {
        let home = self.adapter.prepare_door(profile).await?;
        let epoch = self.lifecycle()?.prepare_startup_door(&home)?;
        match self
            .adapter
            .launch_spec_for_requester(profile, requester, epoch, LaunchMode::Create)
            .await
        {
            Ok(spec) => Ok(spec),
            Err(error) => {
                self.lifecycle()?
                    .on_door_crashed(profile.profile_id, epoch)?;
                Err(error)
            }
        }
    }

    /// The profile a new session will be created under, chosen before the harness
    /// names the session; the selection holds its load through the create.
    pub async fn select_for_create<P: ClaudeSessionPool>(
        &self,
        pool: &P,
    ) -> Result<(AccountProfileId, P::Pending), P::Error> {
        if pool.harness() != AccountHarnessKind::Claude {
            return Err(Error::WrongHarness.into());
        }
        pool.select_for_create().await
    }

    /// The worker a selected or pinned profile needs when none is running for it.
    /// Its door waits in Starting until `confirm_startup_launch`.
    pub async fn prepare_worker_launch<P: ClaudeSessionPool>(
        &self,
        pool: &P,
        id: AccountProfileId,
    ) -> Result<ClaudeLaunchSpec, P::Error> {
        let profile = Self::managed_profile(pool, id).await?;
        Ok(self
            .prepare_profile_worker(&profile, pool.requester())
            .await?)
    }

    /// A session the harness just created in the selected profile's worker: pinned
    /// durably first, then live on the worker's epoch. It never moves to another
    /// profile, and the returned guard is its active load.
    pub async fn pin_created_session<P: ClaudeSessionPool>(
        &self,
        pool: &P,
        session: &SessionRef,
        epoch: DoorEpoch,
        pending: P::Pending,
    ) -> Result<P::Guard, P::Error> {
        let (id, guard) = pool.pin_created(session, pending).await?;
        self.lifecycle()?
            .attach_pinned_session(session.clone(), id, epoch)?;
        Ok(guard)
    }

    /// Admit work for a session live on `id`'s worker at `epoch`. An administrator
    /// closing the profile stops its live sessions too.
    pub async fn admit_pinned_dispatch<P: ClaudeSessionPool>(
        &self,
        pool: &P,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), P::Error> {
        match Self::managed_profile(pool, id).await?.admin_status {
            ProfileAdminStatus::Enabled | ProfileAdminStatus::Draining => {}
            status @ (ProfileAdminStatus::Disabled | ProfileAdminStatus::Retired) => {
                return Err(Error::ProfileClosed { status }.into());
            }
        }
        Ok(self
            .lifecycle()?
            .validate_prompt_dispatch(session, id, epoch)?)
    }

    /// Every session a Claude worker holds or is starting, across profiles: who an
    /// exhaustion found while creating a session must reach.
    pub fn active_sessions(&self) -> Result<Vec<SessionRef>, Error> {
        Ok(self.lifecycle()?.active_sessions())
    }

    /// A boot or on-demand worker initialized under this specification.
    pub fn confirm_startup_launch(&self, spec: &ClaudeLaunchSpec) -> Result<(), Error> {
        self.lifecycle()?.confirm_startup_door(spec)
    }

    /// Phase two, after the worker started and holds the session.
    pub fn confirm_launch(
        &self,
        session: &SessionRef,
        spec: &ClaudeLaunchSpec,
    ) -> Result<ClaudeEpochLivenessHandle, Error> {
        self.lifecycle()?.confirm_door_ready(session, spec)
    }

    /// Phase two, after the worker or the session inside it failed to start.
    pub fn fail_launch(&self, session: &SessionRef, spec: &ClaudeLaunchSpec) -> Result<(), Error> {
        self.lifecycle()?
            .fail_door_start(session, spec.profile_id, spec.epoch)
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

    /// Pin a new session through the pool, then prepare its launch. The session
    /// dispatches only after `confirm_launch`.
    pub async fn select_and_pin<P: ClaudeSessionPool>(
        &self,
        pool: &P,
        session: &SessionRef,
        previous: Option<AccountProfileId>,
    ) -> Result<PreparedClaudeSession<P::Guard>, P::Error> {
        if pool.harness() != AccountHarnessKind::Claude {
            return Err(Error::WrongHarness.into());
        }
        let (id, guard) = pool.select_new(session, previous).await?;
        let spec = self
            .prepare_pinned(pool, id, session, LaunchMode::Create)
            .await?;
        Ok((id, spec, guard))
    }

    /// Restore only onto the session's durable pin. An unusable pin is refused,
    /// never re-selected.
    pub async fn restore_pinned<P: ClaudeSessionPool>(
        &self,
        pool: &P,
        session: &SessionRef,
    ) -> Result<PreparedClaudeSession<P::Guard>, P::Error> {
        if pool.harness() != AccountHarnessKind::Claude {
            return Err(Error::WrongHarness.into());
        }
        let (id, guard) = pool.acquire_pin(session).await?;
        let mode = LaunchMode::RestorePinned {
            session: session.clone(),
        };
        let spec = self.prepare_pinned(pool, id, session, mode).await?;
        Ok((id, spec, guard))
    }

    async fn managed_profile<P: ClaudeSessionPool>(
        pool: &P,
        id: AccountProfileId,
    ) -> Result<AccountProfile, P::Error> {
        Ok(pool
            .load_profile(id)
            .await?
            .filter(managed_claude)
            .ok_or(Error::WrongHarness)?)
    }

    async fn prepare_pinned<P: ClaudeSessionPool>(
        &self,
        pool: &P,
        id: AccountProfileId,
        session: &SessionRef,
        mode: LaunchMode,
    ) -> Result<ClaudeLaunchSpec, P::Error> {
        let profile = Self::managed_profile(pool, id).await?;
        Ok(self
            .prepare_launch(&profile, pool.requester(), session, mode)
            .await?)
    }

    /// One runtime rate-limit status for a profile. A rejection blocks the profile at
    /// once, so the next selection fails over; sent as a sparse, load-bearing update,
    /// an allowed status never clears a block by itself. The controller's refresh
    /// request is not acted on: the Claude CLI has no authoritative usage read.
    pub async fn record_rate_limit_response<P: ClaudeSessionPool>(
        &self,
        pool: &P,
        id: AccountProfileId,
        payload: &[u8],
    ) -> Result<(), P::Error> {
        let health = self.runtime_rate_limit_health(payload)?;
        pool.observe_quota(id, health, QuotaUpdateKind::SparseIncremental, true)
            .await
    }

    /// The reporter and every active session on this machine whose profile draws on
    /// `scope`'s credential class, each once, in a stable order.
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
                .is_some_and(|p| managed_claude(&p) && p.credential == scope.eligibility);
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
    /// profile's own credential class on this machine; a model-scoped rejection names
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
            eligibility: profile.credential,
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

    /// The health a runtime rate-limit status implies, observed now.
    pub fn runtime_rate_limit_health(&self, payload: &[u8]) -> Result<ProfileQuotaHealth, Error> {
        parse_claude_rate_limit_info(payload, self.clock.utc_now().timestamp_millis())
    }
}

/// The pool a person's new Claude sessions draw on: their own personal Claude
/// profiles on this machine.
#[must_use]
pub fn claude_owner_scope(machine_id: MachineId, owner: &PersonId) -> ExhaustionScope {
    ExhaustionScope {
        machine_id,
        harness: AccountHarnessKind::Claude,
        eligibility: CredentialClass::Personal {
            owner_person_id: owner.clone(),
        },
    }
}

fn managed_claude(profile: &AccountProfile) -> bool {
    profile.harness == AccountHarnessKind::Claude
        && profile.home == ProfileHomeKind::ManagedIsolated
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

/// An enabled, managed Claude profile this person may launch: their own personal
/// profile, or a commercial one (whose lease decides the rest).
fn startup_candidate(profile: &AccountProfile, owner: &PersonId) -> bool {
    profile.harness == AccountHarnessKind::Claude
        && profile.home == ProfileHomeKind::ManagedIsolated
        && profile.admin_status == ProfileAdminStatus::Enabled
        && match &profile.credential {
            CredentialClass::Personal { owner_person_id } => owner_person_id == owner,
            CredentialClass::OrgCommercial { .. } => true,
        }
}

#[cfg(test)]
#[path = "session_coordinator_test.rs"]
mod tests;
