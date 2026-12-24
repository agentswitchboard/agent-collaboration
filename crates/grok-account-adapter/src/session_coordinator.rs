use crate::{
    GrokAccountAdapter, GrokAdapterError as Error, GrokCliPort, GrokDoorLifecycleOwner,
    GrokLaunchSpec, SystemGrokCliPort,
};
use std::{
    sync::{Mutex, MutexGuard},
    time::Duration,
};
use switchboard_account_contracts::{
    AccountCredentialCustodyPort, AccountProfile, AccountProfileId, DoorEpoch, LaunchMode, PersonId,
};
use switchboard_credential_custody::HeldVaultCustodyPort;
use workspace_ids::SessionRef;

// Dropping a cancelled lease acquisition must release the lock and fence the pending epoch.
struct PendingLaunch<'a> {
    owner: &'a Mutex<GrokDoorLifecycleOwner>,
    profile: AccountProfileId,
    epoch: DoorEpoch,
    session: Option<&'a SessionRef>,
    prepared: bool,
}
impl Drop for PendingLaunch<'_> {
    fn drop(&mut self) {
        if !self.prepared
            && let Ok(mut owner) = self.owner.lock()
        {
            owner.cancel_preparation(self.profile, self.epoch, self.session);
        }
    }
}

pub struct GrokSessionCoordinator<C = SystemGrokCliPort, V = HeldVaultCustodyPort> {
    adapter: GrokAccountAdapter<C, V>,
    owner: Mutex<GrokDoorLifecycleOwner>,
}
impl<C: GrokCliPort, V: AccountCredentialCustodyPort + Send + Sync> GrokSessionCoordinator<C, V> {
    pub fn new(adapter: GrokAccountAdapter<C, V>, backoff: Duration) -> Self {
        let owner = Mutex::new(GrokDoorLifecycleOwner::new(adapter.clock.clone(), backoff));
        Self { adapter, owner }
    }
    pub fn adapter(&self) -> &GrokAccountAdapter<C, V> {
        &self.adapter
    }
    pub fn lifecycle(&self) -> Result<MutexGuard<'_, GrokDoorLifecycleOwner>, Error> {
        self.owner.lock().map_err(|_| Error::Unavailable)
    }
    pub fn runtime_status(&self, id: AccountProfileId) -> Result<(bool, Option<i64>), Error> {
        Ok(self.lifecycle()?.runtime_status(id, self.adapter.now_ms()))
    }
    pub async fn prepare_session(
        &self,
        p: &AccountProfile,
        requester: &PersonId,
        session: &SessionRef,
        mode: LaunchMode,
    ) -> Result<GrokLaunchSpec, Error> {
        self.prepare(p, requester, Some(session), mode).await
    }

    async fn prepare(
        &self,
        p: &AccountProfile,
        requester: &PersonId,
        session: Option<&SessionRef>,
        mode: LaunchMode,
    ) -> Result<GrokLaunchSpec, Error> {
        let home = self.adapter.homes.prepare_profile_home(p)?;
        let id = p.profile_id;
        let epoch = {
            let mut owner = self.lifecycle()?;
            let epoch = match session {
                Some(session) => owner.prepare_session_door(&home, session, mode.clone())?,
                None => owner.prepare_runtime(&home)?,
            };
            if !owner.is_epoch_alive(id, epoch) {
                match self.adapter.homes.lock_home(p) {
                    Ok((_, guard)) => owner.attach_lock(id, guard)?,
                    Err(error) => {
                        owner.fail_door_start(id, epoch)?;
                        return Err(error);
                    }
                }
            }
            epoch
        };
        let mut pending = PendingLaunch {
            owner: &self.owner,
            profile: id,
            epoch,
            session,
            prepared: false,
        };
        let mut spec = self
            .adapter
            .launch_in_home(home, p, Some(requester), epoch, mode)
            .await?;
        spec.session = session.cloned();
        pending.prepared = true;
        Ok(spec)
    }
    pub fn confirm_session_ready(
        &self,
        session: &SessionRef,
        spec: &GrokLaunchSpec,
    ) -> Result<(), Error> {
        self.lifecycle()?
            .confirm_door_ready(spec.profile_id(), spec.door_epoch, session, spec)
    }
    pub fn fail_session_start(&self, id: AccountProfileId, epoch: DoorEpoch) -> Result<(), Error> {
        self.lifecycle()?.fail_door_start(id, epoch)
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
}
