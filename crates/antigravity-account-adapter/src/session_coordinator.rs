//! The Antigravity accounts' doors. The Host prepares a worker's launch here, confirms or
//! fails it after initialization, and reports its retirement.
use crate::AntigravityClock;
use crate::{
    AntigravityAccountAdapter, AntigravityAdapterError as Error, AntigravityCliPort,
    AntigravityDoorLifecycleOwner, AntigravityLaunchSpec, AntigravityLifecycleFences,
    AntigravityProfileHome,
};
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, DoorEpoch, LaunchMode, PersonId,
    SessionLoadFences,
};
use switchboard_account_machines::{DoorAvailability, RuntimeState};
use workspace_ids::SessionRef;

pub struct AntigravitySessionCoordinator<C> {
    adapter: AntigravityAccountAdapter<C>,
    lifecycle: Arc<Mutex<AntigravityDoorLifecycleOwner>>,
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
            lifecycle: Arc::new(Mutex::new(AntigravityDoorLifecycleOwner::new(
                clock,
                crash_backoff,
            ))),
        }
    }

    pub fn adapter(&self) -> &AntigravityAccountAdapter<C> {
        &self.adapter
    }

    /// The lifecycle as the managed pool fences sessions and workers through it.
    pub fn fences(&self) -> Arc<dyn SessionLoadFences> {
        Arc::new(AntigravityLifecycleFences(self.lifecycle.clone()))
    }

    /// The worker an account needs when none is running for it. Its door waits in
    /// Starting until `confirm_worker_ready`.
    pub async fn prepare_worker_launch(
        &self,
        profile: &AccountProfile,
        requester: &PersonId,
    ) -> Result<AntigravityLaunchSpec, Error> {
        if profile.harness != AccountHarnessKind::Antigravity {
            return Err(Error::WrongHarness);
        }
        if &profile.owner_person_id != requester {
            return Err(Error::OwnerMismatch);
        }
        let home = self.adapter.prepare_for_launch(profile).await?;
        let epoch = self.prepare_epoch(profile, &home).await?;
        let launch = self
            .adapter
            .launch_prepared(profile, &home, epoch, LaunchMode::Create)
            .await;
        if launch.is_err() {
            self.lifecycle()?
                .fail_door_start(profile.profile_id, epoch)?;
        }
        launch
    }

    fn lifecycle(&self) -> Result<MutexGuard<'_, AntigravityDoorLifecycleOwner>, Error> {
        self.lifecycle.lock().map_err(|_| Error::DoorUnavailable)
    }

    /// Serialize the check and cleanup for this profile only.
    async fn prepare_epoch(
        &self,
        profile: &AccountProfile,
        home: &AntigravityProfileHome,
    ) -> Result<DoorEpoch, Error> {
        let gate = self.lifecycle()?.preparation_gate(home)?;
        let permit = gate.lock_owned().await;
        {
            let lifecycle = self.lifecycle()?;
            if matches!(
                lifecycle.door_state(home.profile_id),
                Some(RuntimeState::Starting { .. } | RuntimeState::Ready { .. })
            ) {
                return Err(Error::DoorUnavailable);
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
        self.lifecycle()?.begin_door_start(home)
    }

    /// The worker initialized under this specification.
    pub fn confirm_worker_ready(&self, spec: &AntigravityLaunchSpec) -> Result<(), Error> {
        self.lifecycle()?.confirm_startup(spec)
    }

    pub fn on_door_crashed(&self, id: AccountProfileId, epoch: DoorEpoch) -> Result<(), Error> {
        self.lifecycle()?.on_door_crashed(id, epoch)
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

#[cfg(test)]
#[path = "session_coordinator_test.rs"]
pub(crate) mod tests;
