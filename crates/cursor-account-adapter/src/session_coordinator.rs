use crate::{
    CursorAccountAdapter, CursorAdapterError as Error, CursorCliPort, CursorDoorLifecycleOwner,
    CursorLaunchSpec, SystemCursorCliPort,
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
    owner: &'a Mutex<CursorDoorLifecycleOwner>,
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

pub struct CursorSessionCoordinator<C = SystemCursorCliPort, V = HeldVaultCustodyPort> {
    adapter: CursorAccountAdapter<C, V>,
    owner: Mutex<CursorDoorLifecycleOwner>,
}
impl<C: CursorCliPort, V: AccountCredentialCustodyPort + Send + Sync>
    CursorSessionCoordinator<C, V>
{
    pub fn new(adapter: CursorAccountAdapter<C, V>, backoff: Duration) -> Self {
        let owner = Mutex::new(CursorDoorLifecycleOwner::new(
            adapter.clock.clone(),
            backoff,
        ));
        Self { adapter, owner }
    }
    pub fn adapter(&self) -> &CursorAccountAdapter<C, V> {
        &self.adapter
    }
    pub fn lifecycle(&self) -> Result<MutexGuard<'_, CursorDoorLifecycleOwner>, Error> {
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
    ) -> Result<CursorLaunchSpec, Error> {
        self.prepare(p, requester, Some(session), mode).await
    }
    pub async fn prepare_startup_door(
        &self,
        profiles: Vec<AccountProfile>,
        requester: &PersonId,
        executable: &std::path::Path,
    ) -> Result<CursorLaunchSpec, Error> {
        use switchboard_account_contracts::{
            AccountHarnessKind, AuthProbeResult, CredentialClass, ProfileAdminStatus,
            ProfileHomeKind,
        };
        use switchboard_account_machines::{
            PrincipalHealth, SelectionCandidate, select_for_new_session,
        };
        let mut candidates = Vec::new();
        for profile in &profiles {
            if profile.harness != AccountHarnessKind::Cursor
                || profile.home != ProfileHomeKind::ManagedIsolated
                || profile.admin_status != ProfileAdminStatus::Enabled
                || !matches!(&profile.credential,CredentialClass::Personal{owner_person_id} if owner_person_id==requester)
            {
                continue;
            }
            let (runtime_alive, cooldown_until_ms) = self.runtime_status(profile.profile_id)?;
            if !runtime_alive
                || !matches!(
                    self.adapter
                        .probe_with_executable(profile, executable)
                        .await,
                    Ok(AuthProbeResult::Authenticated { .. })
                )
            {
                continue;
            }
            candidates.push(SelectionCandidate {
                profile_id: profile.profile_id,
                harness: profile.harness,
                label: profile.label.clone(),
                credential: profile.credential.clone(),
                admin_status: profile.admin_status,
                credit_usage_policy: profile.credit_usage_policy,
                weekly_quota_floor_bps: profile.weekly_quota_floor_bps,
                principal: PrincipalHealth::Authenticated,
                runtime_alive,
                cooldown_until_ms,
                quota_unavailable: false,
                quota: None,
                load_snapshot: Default::default(),
                run_rate: Default::default(),
            });
        }
        let selected = select_for_new_session(
            AccountHarnessKind::Cursor,
            &candidates,
            requester.clone(),
            self.adapter.now_ms(),
            None,
            &mut Default::default(),
        )
        .map_err(|_| Error::Unavailable)?;
        let profile = profiles
            .iter()
            .find(|p| p.profile_id == selected)
            .ok_or(Error::Unavailable)?;
        self.prepare(profile, requester, None, LaunchMode::Create)
            .await
    }
    pub fn confirm_startup(&self, spec: &CursorLaunchSpec) -> Result<(), Error> {
        if spec.session.is_some() {
            return Err(Error::StaleEpoch);
        }
        self.lifecycle()?.confirm_runtime(spec)
    }
    async fn prepare(
        &self,
        p: &AccountProfile,
        requester: &PersonId,
        session: Option<&SessionRef>,
        mode: LaunchMode,
    ) -> Result<CursorLaunchSpec, Error> {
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
        spec: &CursorLaunchSpec,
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
