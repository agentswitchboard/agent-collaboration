use crate::{
    CursorAdapterError as Error, CursorLaunchSpec, CursorProfileHome, launch_spec::check_expiry,
};
use router_clock::RuntimeClock;
use state_machine_core::StateMachine;
use std::{
    collections::BTreeMap,
    fs::File,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use switchboard_account_contracts::{
    AccountProfileId, DoorEpoch, EpochBoundAppServerLiveness, LaunchMode,
};
use switchboard_account_machines::{
    ProfileRuntimeLifecycleMachine as Machine, RuntimeEvent, RuntimeState,
};
use workspace_ids::SessionRef;

pub struct CursorEpochLiveness {
    ready: Arc<AtomicU64>,
    epoch: DoorEpoch,
}
impl EpochBoundAppServerLiveness for CursorEpochLiveness {
    fn expected_epoch(&self) -> DoorEpoch {
        self.epoch
    }
    fn is_alive(&self) -> bool {
        self.epoch != DoorEpoch::initial()
            && self.ready.load(Ordering::Acquire) == self.epoch.value()
    }
}
struct Door {
    home: CursorProfileHome,
    state: RuntimeState,
    ready: Arc<AtomicU64>,
    lock: Option<File>,
}
impl Door {
    fn transition(&mut self, event: RuntimeEvent) -> Result<(), Error> {
        let (next, _) = Machine::transition(&self.state, event).map_err(|_| Error::StaleEpoch)?;
        self.state = next;
        self.ready.store(
            if let RuntimeState::Ready { epoch } = next {
                epoch.value()
            } else {
                0
            },
            Ordering::Release,
        );
        Ok(())
    }
}
impl Drop for Door {
    fn drop(&mut self) {
        self.ready.store(0, Ordering::Release);
    }
}

struct Binding {
    id: AccountProfileId,
    epoch: DoorEpoch,
    mode: LaunchMode,
    confirmed: bool,
}
pub struct CursorDoorLifecycleOwner {
    clock: Arc<dyn RuntimeClock>,
    backoff_ms: i64,
    doors: BTreeMap<AccountProfileId, Door>,
    sessions: BTreeMap<SessionRef, Binding>,
}
impl CursorDoorLifecycleOwner {
    pub fn new(clock: Arc<dyn RuntimeClock>, backoff: Duration) -> Self {
        Self {
            clock,
            backoff_ms: i64::try_from(backoff.as_millis())
                .unwrap_or(i64::MAX)
                .max(1),
            doors: BTreeMap::new(),
            sessions: BTreeMap::new(),
        }
    }
    fn now(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }
    pub fn runtime_status(&self, id: AccountProfileId, now_ms: i64) -> (bool, Option<i64>) {
        // The selector requires a startable profile even for a cold start. Dispatch requires Ready below.
        match self
            .doors
            .get(&id)
            .map(|d| d.state)
            .unwrap_or_else(RuntimeState::initial)
        {
            RuntimeState::Unhealthy {
                backoff_until_ms, ..
            } if backoff_until_ms > now_ms => (false, Some(backoff_until_ms)),
            RuntimeState::Stopping { .. } | RuntimeState::Starting { .. } => (false, None),
            RuntimeState::Ready { .. }
            | RuntimeState::Stopped { .. }
            | RuntimeState::Unhealthy { .. } => (true, None),
        }
    }
    pub fn is_epoch_alive(&self, id: AccountProfileId, epoch: DoorEpoch) -> bool {
        self.doors
            .get(&id)
            .is_some_and(|d| d.state.is_epoch_alive(epoch))
    }
    pub fn liveness(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<CursorEpochLiveness, Error> {
        Ok(CursorEpochLiveness {
            ready: self
                .doors
                .get(&id)
                .ok_or(Error::DoorNotReady)?
                .ready
                .clone(),
            epoch,
        })
    }
    pub(crate) fn prepare_runtime(&mut self, home: &CursorProfileHome) -> Result<DoorEpoch, Error> {
        let now_ms = self.now();
        let door = self.doors.entry(home.profile_id).or_insert_with(|| Door {
            home: home.clone(),
            state: RuntimeState::initial(),
            ready: Arc::default(),
            lock: None,
        });
        if door.home != *home {
            return Err(Error::OutsideScope);
        }
        if let RuntimeState::Ready { epoch } = door.state {
            return Ok(epoch);
        }
        door.transition(RuntimeEvent::Spawn { now_ms })?;
        Ok(door.state.current_epoch())
    }
    pub fn prepare_session_door(
        &mut self,
        home: &CursorProfileHome,
        session: &SessionRef,
        mode: LaunchMode,
    ) -> Result<DoorEpoch, Error> {
        if matches!(&mode,LaunchMode::RestorePinned{session:pinned} if pinned!=session) {
            return Err(Error::OutsideScope);
        }
        if let Some(binding) = self.sessions.get(session)
            && (binding.id != home.profile_id
                || mode == LaunchMode::Create
                || self.is_epoch_alive(binding.id, binding.epoch))
        {
            return Err(Error::StaleEpoch);
        }
        let epoch = self.prepare_runtime(home)?;
        self.sessions.insert(
            session.clone(),
            Binding {
                id: home.profile_id,
                epoch,
                mode,
                confirmed: false,
            },
        );
        Ok(epoch)
    }
    pub(crate) fn cancel_preparation(
        &mut self,
        id: AccountProfileId,
        epoch: DoorEpoch,
        session: Option<&SessionRef>,
    ) {
        if self.is_epoch_alive(id, epoch) {
            if let Some(session) = session
                && self
                    .sessions
                    .get(session)
                    .is_some_and(|pin| pin.id == id && pin.epoch == epoch && !pin.confirmed)
            {
                self.sessions.remove(session);
            }
        } else {
            let _ = self.fail_door_start(id, epoch);
        }
    }
    pub(crate) fn attach_lock(&mut self, id: AccountProfileId, lock: File) -> Result<(), Error> {
        let door = self.doors.get_mut(&id).ok_or(Error::DoorNotReady)?;
        door.lock = Some(lock);
        Ok(())
    }
    pub(crate) fn confirm_runtime(&mut self, spec: &CursorLaunchSpec) -> Result<(), Error> {
        if let Some(expires) = spec.expires_at_ms {
            check_expiry(self.now(), expires)?;
        }
        let door = self
            .doors
            .get_mut(&spec.profile_id())
            .ok_or(Error::StaleEpoch)?;
        if door.home != spec.home || door.home.read_only_skill_roots != spec.read_only_skill_roots {
            return Err(Error::OutsideScope);
        }
        if !door.state.is_epoch_alive(spec.door_epoch) {
            door.transition(RuntimeEvent::Started {
                epoch: spec.door_epoch,
            })?;
        }
        Ok(())
    }
    pub fn confirm_door_ready(
        &mut self,
        id: AccountProfileId,
        epoch: DoorEpoch,
        session: &SessionRef,
        spec: &CursorLaunchSpec,
    ) -> Result<(), Error> {
        let binding = self.sessions.get(session).ok_or(Error::StaleEpoch)?;
        if binding.confirmed
            || binding.id != id
            || binding.epoch != epoch
            || spec.profile_id() != id
            || spec.door_epoch != epoch
            || spec.mode != binding.mode
            || spec.session.as_ref() != Some(session)
        {
            return Err(Error::StaleEpoch);
        }
        if let Err(error) = self.confirm_runtime(spec) {
            self.cancel_preparation(id, epoch, Some(session));
            return Err(error);
        }
        self.sessions
            .get_mut(session)
            .ok_or(Error::StaleEpoch)?
            .confirmed = true;
        Ok(())
    }
    pub fn on_door_crashed(&mut self, id: AccountProfileId, epoch: DoorEpoch) -> Result<(), Error> {
        let backoff_until_ms = self.now().saturating_add(self.backoff_ms);
        let door = self.doors.get_mut(&id).ok_or(Error::StaleEpoch)?;
        door.transition(RuntimeEvent::Crash {
            epoch,
            backoff_until_ms,
        })?;
        door.lock = None;
        Ok(())
    }
    pub fn fail_door_start(&mut self, id: AccountProfileId, epoch: DoorEpoch) -> Result<(), Error> {
        if !self
            .doors
            .get(&id)
            .is_some_and(|door| door.state == RuntimeState::Starting { epoch })
        {
            return Err(Error::StaleEpoch);
        }
        self.on_door_crashed(id, epoch)
    }
    pub fn validate_prompt_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        let binding = self.sessions.get(session).ok_or(Error::StaleEpoch)?;
        if binding.id != id || binding.epoch != epoch {
            return Err(Error::StaleEpoch);
        }
        if !binding.confirmed || !self.is_epoch_alive(id, epoch) {
            return Err(Error::DoorNotReady);
        }
        Ok(())
    }
    pub fn validate_warm_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
    ) -> Result<(), Error> {
        let epoch = self.sessions.get(session).ok_or(Error::StaleEpoch)?.epoch;
        self.validate_prompt_dispatch(session, id, epoch)
    }
}
