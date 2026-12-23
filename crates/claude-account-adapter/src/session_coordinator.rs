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
    AccountCredentialCustodyPort, AccountHarnessKind, AccountProfile, AccountProfileId,
    CredentialClass, DoorEpoch, LaunchMode, PersonId, ProfileAdminStatus, ProfileHomeKind,
    ProfileQuotaHealth,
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
            let home = match self.adapter.prepare_door(profile).await {
                Ok(home) => home,
                Err(error) => {
                    refusal = error;
                    continue;
                }
            };
            let epoch = self.lifecycle()?.prepare_startup_door(&home)?;
            match self
                .adapter
                .launch_spec_for_requester(profile, owner, epoch, LaunchMode::Create)
                .await
            {
                Ok(spec) => return Ok(spec),
                Err(error) => {
                    self.lifecycle()?
                        .on_door_crashed(profile.profile_id, epoch)?;
                    refusal = error;
                }
            }
        }
        Err(refusal)
    }

    /// The boot worker initialized under this specification.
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

    /// The health a runtime rate-limit status implies, observed now.
    pub fn runtime_rate_limit_health(&self, payload: &[u8]) -> Result<ProfileQuotaHealth, Error> {
        parse_claude_rate_limit_info(payload, self.clock.utc_now().timestamp_millis())
    }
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
