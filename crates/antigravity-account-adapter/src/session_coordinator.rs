//! The coordinator owns session launch and prompt fencing. At boot the Host prepares
//! a door here, confirms or fails it after initialization, then reports retirement.
use crate::AntigravityClock;
use crate::{
    AntigravityAccountAdapter, AntigravityAdapterError as Error, AntigravityCliPort,
    AntigravityDoorLifecycleOwner, AntigravityEpochLivenessHandle, AntigravityLaunchSpec,
    AntigravityProfileHome,
};
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AuthProbeResult, DoorEpoch, LaunchMode,
    PersonId, ProfileAdminStatus,
};
use switchboard_account_machines::{DoorAvailability, RuntimeState};
use workspace_ids::SessionRef;

/// Controller operations scoped to one request. The adapter never opens a second store.
pub trait AntigravitySessionPool: Sync {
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
}

enum SessionRequest {
    Create { previous: Option<AccountProfileId> },
    Restore,
}

pub struct AntigravitySessionCoordinator<C> {
    adapter: AntigravityAccountAdapter<C>,
    lifecycle: Mutex<AntigravityDoorLifecycleOwner>,
}

impl<C> AntigravitySessionCoordinator<C>
where
    C: AntigravityCliPort,
{
    pub fn new(
        adapter: AntigravityAccountAdapter<C>,
        clock: Arc<dyn AntigravityClock>,
        crash_backoff: Duration,
    ) -> Self {
        Self {
            adapter,
            lifecycle: Mutex::new(AntigravityDoorLifecycleOwner::new(clock, crash_backoff)),
        }
    }

    pub fn adapter(&self) -> &AntigravityAccountAdapter<C> {
        &self.adapter
    }

    fn lifecycle(&self) -> Result<MutexGuard<'_, AntigravityDoorLifecycleOwner>, Error> {
        self.lifecycle.lock().map_err(|_| Error::DoorUnavailable)
    }

    pub async fn select_and_pin<P: AntigravitySessionPool>(
        &self,
        pool: &P,
        session: &SessionRef,
        previous: Option<AccountProfileId>,
    ) -> Result<(AccountProfileId, AntigravityLaunchSpec, P::Guard), P::Error> {
        self.prepare_pinned(pool, session, SessionRequest::Create { previous })
            .await
    }

    pub async fn restore_pinned<P: AntigravitySessionPool>(
        &self,
        pool: &P,
        session: &SessionRef,
    ) -> Result<(AccountProfileId, AntigravityLaunchSpec, P::Guard), P::Error> {
        self.prepare_pinned(pool, session, SessionRequest::Restore)
            .await
    }

    async fn prepare_pinned<P: AntigravitySessionPool>(
        &self,
        pool: &P,
        session: &SessionRef,
        request: SessionRequest,
    ) -> Result<(AccountProfileId, AntigravityLaunchSpec, P::Guard), P::Error> {
        if pool.harness() != AccountHarnessKind::Antigravity {
            return Err(Error::WrongHarness.into());
        }
        let (id, guard, mode) = match request {
            SessionRequest::Create { previous } => {
                let (id, guard) = pool.select_new(session, previous).await?;
                (id, guard, LaunchMode::Create)
            }
            SessionRequest::Restore => {
                let (id, guard) = pool.acquire_pin(session).await?;
                (
                    id,
                    guard,
                    LaunchMode::RestorePinned {
                        session: session.clone(),
                    },
                )
            }
        };
        let profile = pool
            .load_profile(id)
            .await?
            .ok_or(Error::NoEligibleProfile)?;
        if profile.profile_id != id || profile.harness != AccountHarnessKind::Antigravity {
            return Err(Error::WrongHarness.into());
        }
        let spec = self
            .prepare_launch(&profile, pool.requester(), session, mode)
            .await?;
        Ok((id, spec, guard))
    }

    /// Serialize the check and cleanup for this profile only. A join commits under the
    /// lifecycle lock so a concurrent crash cannot turn it into an unpruned restart.
    async fn prepare_epoch(
        &self,
        profile: &AccountProfile,
        home: &AntigravityProfileHome,
        session: Option<(&SessionRef, &LaunchMode)>,
    ) -> Result<DoorEpoch, Error> {
        let gate = self.lifecycle()?.preparation_gate(home)?;
        let permit = gate.lock_owned().await;
        {
            let mut lifecycle = self.lifecycle()?;
            if matches!(
                lifecycle.door_state(home.profile_id),
                Some(RuntimeState::Starting { .. } | RuntimeState::Ready { .. })
            ) {
                let (session, mode) = session.ok_or(Error::DoorUnavailable)?;
                return lifecycle.prepare_session_door(home, session, mode);
            }
            if let Some((session, mode)) = session {
                lifecycle.check_session_entry(session, home.profile_id, mode)?;
            }
            if !lifecycle
                .door_availability(home.profile_id)
                .serves_new_sessions
            {
                return Err(Error::DoorUnavailable);
            }
        }
        // The blocking task retains the permit even if its caller is cancelled.
        let homes = self.adapter.homes().clone();
        let profile = profile.clone();
        let _permit = tokio::task::spawn_blocking(move || {
            if let Err(error) = homes.prune_stale_router_mcp_cache_dirs(&profile) {
                tracing::warn!(%error, "could not prune stale Antigravity MCP caches");
            }
            permit
        })
        .await
        .map_err(|_| Error::DoorUnavailable)?;
        let mut lifecycle = self.lifecycle()?;
        match session {
            Some((session, mode)) => lifecycle.prepare_session_door(home, session, mode),
            None => lifecycle.begin_door_start(home),
        }
    }

    /// Phase one: the profile's door and the session's specification, with the
    /// session waiting on its epoch. The specification authorizes nothing until
    /// `confirm_launch` succeeds. If the specification cannot be built, the
    /// waiting session is failed at once so no door stays half-started.
    async fn prepare_launch(
        &self,
        profile: &AccountProfile,
        requester: &PersonId,
        session: &SessionRef,
        mode: LaunchMode,
    ) -> Result<AntigravityLaunchSpec, Error> {
        if &profile.owner_person_id != requester {
            return Err(Error::OwnerMismatch);
        }
        let home = self.adapter.prepare_for_launch(profile).await?;
        let epoch = self
            .prepare_epoch(profile, &home, Some((session, &mode)))
            .await?;
        match self
            .adapter
            .launch_prepared(profile, &home, epoch, mode)
            .await
        {
            Ok(spec) => Ok(spec),
            Err(error) => {
                self.lifecycle()?
                    .fail_session(session, profile.profile_id, epoch)?;
                Err(error)
            }
        }
    }

    /// Boot tries the owner's enabled profiles in creation order. The chosen door waits in
    /// Starting until `confirm_startup_door_ready`. A candidate whose specification
    /// cannot be built has its door failed before the next is tried. `None` of them
    /// usable is a refusal, never a launch on the ambient environment.
    pub async fn prepare_startup_door(
        &self,
        profiles: &[AccountProfile],
        owner: &PersonId,
    ) -> Result<AntigravityLaunchSpec, Error> {
        let mut candidates: Vec<&AccountProfile> = profiles
            .iter()
            .filter(|profile| startup_candidate(profile, owner))
            .collect();
        candidates.sort_by_key(|profile| (profile.created_at_ms, profile.profile_id));
        let mut refusal = Error::NoEligibleProfile;
        for profile in candidates {
            // A boot launch has no session selection pass to check the bound identity.
            let home = match self.adapter.prepare_door(profile).await {
                Ok(home) => home,
                Err(error) => {
                    refusal = error;
                    continue;
                }
            };
            if !matches!(
                self.adapter.probe_prepared_auth(profile, &home).await,
                Ok(AuthProbeResult::Authenticated { .. })
            ) {
                continue;
            }
            let epoch = match self.prepare_epoch(profile, &home, None).await {
                Ok(epoch) => epoch,
                Err(error) => {
                    refusal = error;
                    continue;
                }
            };
            match self
                .adapter
                .launch_prepared(profile, &home, epoch, LaunchMode::Create)
                .await
            {
                Ok(spec) => return Ok(spec),
                Err(error) => {
                    self.lifecycle()?
                        .fail_door_start(profile.profile_id, epoch)?;
                    refusal = error;
                }
            }
        }
        Err(refusal)
    }

    /// The boot worker initialized under this specification.
    pub fn confirm_startup_door_ready(&self, spec: &AntigravityLaunchSpec) -> Result<(), Error> {
        self.lifecycle()?.confirm_startup(spec)
    }

    /// Phase two, after the worker started and holds the session.
    pub fn confirm_launch(
        &self,
        session: &SessionRef,
        spec: &AntigravityLaunchSpec,
    ) -> Result<AntigravityEpochLivenessHandle, Error> {
        self.lifecycle()?.confirm_session(session, spec)
    }

    /// Phase two, after the worker or the session inside it failed to start.
    pub fn fail_launch(
        &self,
        session: &SessionRef,
        spec: &AntigravityLaunchSpec,
    ) -> Result<(), Error> {
        self.lifecycle()?
            .fail_session(session, spec.profile_id, spec.epoch)
    }

    pub fn on_door_crashed(&self, id: AccountProfileId, epoch: DoorEpoch) -> Result<(), Error> {
        self.lifecycle()?.on_door_crashed(id, epoch)
    }

    /// A session just created on `id`'s worker is live there, and stays with that account.
    pub fn attach_created_session(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        self.lifecycle()?
            .attach_pinned_session(session.clone(), id, epoch)
    }

    /// Every session an Antigravity worker holds or is starting, on any account.
    pub fn active_sessions(&self) -> Result<Vec<SessionRef>, Error> {
        Ok(self.lifecycle()?.active_sessions())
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

    pub fn fail_door_start(&self, id: AccountProfileId, epoch: DoorEpoch) -> Result<(), Error> {
        self.lifecycle()?.fail_door_start(id, epoch)
    }
}

fn startup_candidate(profile: &AccountProfile, owner: &PersonId) -> bool {
    profile.harness == AccountHarnessKind::Antigravity
        && profile.admin_status == ProfileAdminStatus::Enabled
        && &profile.owner_person_id == owner
}

#[cfg(test)]
#[path = "session_coordinator_test.rs"]
pub(crate) mod tests;
