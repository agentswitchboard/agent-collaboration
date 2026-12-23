//! One Claude session launch from start to finish: the profile's home, its door
//! epoch, the launch specification, and then the worker's confirmation or failure.
//! The Host only forwards these calls; it never sequences them itself.
use crate::{
    ClaudeAccountAdapter, ClaudeAdapterError as Error, ClaudeCliPort, ClaudeDoorLifecycleOwner,
    ClaudeEpochLivenessHandle, ClaudeLaunchSpec, parse_claude_rate_limit_info,
};
use router_clock::RuntimeClock;
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use switchboard_account_contracts::{
    AccountCredentialCustodyPort, AccountProfile, AccountProfileId, DoorEpoch, LaunchMode,
    PersonId, ProfileQuotaHealth,
};
use switchboard_account_machines::{DoorAvailability, RuntimeState};
use workspace_ids::SessionRef;

pub struct ClaudeSessionCoordinator<C, V> {
    adapter: ClaudeAccountAdapter<C, V>,
    clock: Arc<dyn RuntimeClock>,
    lifecycle: Mutex<ClaudeDoorLifecycleOwner>,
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
            lifecycle: Mutex::new(ClaudeDoorLifecycleOwner::new(clock.clone(), crash_backoff)),
            clock,
        }
    }

    pub fn adapter(&self) -> &ClaudeAccountAdapter<C, V> {
        &self.adapter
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

    /// The health a runtime rate-limit status implies, observed now.
    pub fn runtime_rate_limit_health(&self, payload: &[u8]) -> Result<ProfileQuotaHealth, Error> {
        parse_claude_rate_limit_info(payload, self.clock.utc_now().timestamp_millis())
    }
}

#[cfg(test)]
#[path = "session_coordinator_test.rs"]
mod tests;
