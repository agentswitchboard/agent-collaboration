//! Per-profile Claude worker doors and the prompt fence that pins each session to one door.
use crate::{ClaudeAdapterError as Error, ClaudeLaunchSpec, ClaudeProfileHome};
use router_clock::RuntimeClock;
use state_machine_core::{StateMachine, TransitionError};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use switchboard_account_contracts::{
    AccountProfileId, DoorEpoch, EpochBoundAppServerLiveness, LaunchMode, SessionFenceError,
    SessionLoadFences,
};
use switchboard_account_machines::{
    DoorAvailability, ProfileRuntimeLifecycleMachine, RuntimeEvent, RuntimeState,
};
use workspace_ids::SessionRef;

/// Alive only while its exact epoch is the door's ready epoch. A crash or stop
/// clears it, and a later epoch never revives it.
pub struct ClaudeEpochLivenessHandle {
    expected: DoorEpoch,
    ready: Arc<AtomicU64>,
}
impl EpochBoundAppServerLiveness for ClaudeEpochLivenessHandle {
    fn expected_epoch(&self) -> DoorEpoch {
        self.expected
    }
    fn is_alive(&self) -> bool {
        self.expected.value() != 0 && self.ready.load(Ordering::Acquire) == self.expected.value()
    }
}

struct Door {
    home: ClaudeProfileHome,
    state: RuntimeState,
    ready: Arc<AtomicU64>,
}
impl Door {
    fn transition(&mut self, event: RuntimeEvent) -> Result<(), Error> {
        let (next, _) = ProfileRuntimeLifecycleMachine::transition(&self.state, event).map_err(
            |failure| match (failure, event) {
                (
                    TransitionError::Stale,
                    RuntimeEvent::Started { epoch }
                    | RuntimeEvent::Crash { epoch, .. }
                    | RuntimeEvent::Stop { epoch }
                    | RuntimeEvent::Stopped { epoch },
                ) => Error::StaleDoorEpoch {
                    expected: self.state.current_epoch(),
                    observed: epoch,
                },
                (TransitionError::Stale, RuntimeEvent::Spawn { .. })
                | (TransitionError::Domain(_) | TransitionError::NotAllowed { .. }, _) => {
                    Error::DoorUnavailable
                }
            },
        )?;
        self.state = next;
        let ready = match next {
            RuntimeState::Ready { epoch } => epoch.value(),
            RuntimeState::Starting { .. }
            | RuntimeState::Stopping { .. }
            | RuntimeState::Stopped { .. }
            | RuntimeState::Unhealthy { .. } => 0,
        };
        self.ready.store(ready, Ordering::Release);
        Ok(())
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.ready.store(0, Ordering::Release);
    }
}

/// What a prepared session launch is for. Only a specification made for the same
/// purpose can confirm it: a create never stands in for a restore, nor the reverse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchPurpose {
    Create,
    RestorePinned,
}
impl From<&LaunchMode> for LaunchPurpose {
    fn from(mode: &LaunchMode) -> Self {
        match mode {
            LaunchMode::Create => Self::Create,
            LaunchMode::RestorePinned { .. } => Self::RestorePinned,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionPin {
    /// Prepared on a door epoch whose worker has not confirmed yet. Never dispatches.
    Starting {
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
        purpose: LaunchPurpose,
    },
    Live {
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    },
    NeedsRestorePinned {
        profile_id: AccountProfileId,
    },
}
impl SessionPin {
    fn profile_id(self) -> AccountProfileId {
        match self {
            Self::Starting { profile_id, .. }
            | Self::Live { profile_id, .. }
            | Self::NeedsRestorePinned { profile_id } => profile_id,
        }
    }
}

/// The lifecycle as the managed pool reaches it, behind the lock it shares with launches.
pub struct ClaudeLifecycleFences(pub Arc<Mutex<ClaudeDoorLifecycleOwner>>);

impl SessionLoadFences for ClaudeLifecycleFences {
    fn begin_load(
        &self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), SessionFenceError> {
        self.0
            .lock()
            .map_err(|_| SessionFenceError::Unavailable)?
            .begin_load(session, profile_id, epoch)
            .map_err(Into::into)
    }
    fn confirm_load(
        &self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), SessionFenceError> {
        self.0
            .lock()
            .map_err(|_| SessionFenceError::Unavailable)?
            .confirm_load(session, profile_id, epoch)
            .map_err(Into::into)
    }
    fn fail_load(&self, session: &SessionRef, profile_id: AccountProfileId, epoch: DoorEpoch) {
        if let Ok(mut owner) = self.0.lock() {
            // A worker that exited meanwhile already fenced the session.
            let _ = owner.fail_door_start(session, profile_id, epoch);
        }
    }
    fn close_session(&self, session: &SessionRef) {
        if let Ok(mut owner) = self.0.lock() {
            owner.close_session(session);
        }
    }
    fn worker_exited(&self, profile_id: AccountProfileId, epoch: DoorEpoch) {
        if let Ok(mut owner) = self.0.lock() {
            // Refused only when this epoch already ended.
            let _ = owner.on_door_crashed(profile_id, epoch);
        }
    }
    fn worker_stopped(&self, profile_id: AccountProfileId, epoch: DoorEpoch) {
        if let Ok(mut owner) = self.0.lock() {
            // Refused only when this epoch already ended.
            let _ = owner.stop_door(profile_id, epoch);
        }
    }
    fn set_signing_in(&self, profile_id: AccountProfileId, signing_in: bool) {
        if let Ok(mut owner) = self.0.lock() {
            owner.set_signing_in(profile_id, signing_in);
        }
    }
}

pub struct ClaudeDoorLifecycleOwner {
    clock: Arc<dyn RuntimeClock>,
    crash_backoff_ms: i64,
    doors: BTreeMap<AccountProfileId, Door>,
    sessions: BTreeMap<SessionRef, SessionPin>,
    signing_in: BTreeSet<AccountProfileId>,
}

fn fenced(session: &SessionRef, profile_id: AccountProfileId) -> Error {
    Error::PinnedSessionFenced {
        session: session.clone(),
        profile_id,
    }
}

impl ClaudeDoorLifecycleOwner {
    pub fn new(clock: Arc<dyn RuntimeClock>, crash_backoff: Duration) -> Self {
        Self {
            clock,
            // A positive sub-millisecond backoff must still fence an immediate restart.
            crash_backoff_ms: i64::try_from(crash_backoff.as_millis())
                .unwrap_or(i64::MAX)
                .max(1),
            doors: BTreeMap::new(),
            sessions: BTreeMap::new(),
            signing_in: BTreeSet::new(),
        }
    }

    fn now_ms(&self) -> i64 {
        self.clock.utc_now().timestamp_millis()
    }

    pub fn door_state(&self, profile_id: AccountProfileId) -> Option<RuntimeState> {
        self.doors.get(&profile_id).map(|door| door.state)
    }

    /// Register the prepared home once. A restart cannot move the door elsewhere.
    pub fn start_door(&mut self, home: &ClaudeProfileHome) -> Result<DoorEpoch, Error> {
        let now_ms = self.now_ms();
        let door = self.doors.entry(home.profile_id).or_insert_with(|| Door {
            home: home.clone(),
            state: RuntimeState::initial(),
            ready: Arc::default(),
        });
        if &door.home != home {
            return Err(Error::InvalidProfileDirectory {
                reason: "profile home changed on restart",
            });
        }
        door.transition(RuntimeEvent::Spawn { now_ms })?;
        Ok(door.state.current_epoch())
    }

    fn door_mut(&mut self, profile_id: AccountProfileId) -> Result<&mut Door, Error> {
        self.doors
            .get_mut(&profile_id)
            .ok_or(Error::DoorUnavailable)
    }

    pub fn mark_ready(
        &mut self,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<ClaudeEpochLivenessHandle, Error> {
        let door = self.door_mut(profile_id)?;
        door.transition(RuntimeEvent::Started { epoch })?;
        Ok(ClaudeEpochLivenessHandle {
            expected: epoch,
            ready: door.ready.clone(),
        })
    }

    /// A crashed worker's epoch dies, and every session live on it must restore pinned.
    pub fn on_door_crashed(
        &mut self,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        let backoff_until_ms = self.now_ms().saturating_add(self.crash_backoff_ms);
        self.door_mut(profile_id)?.transition(RuntimeEvent::Crash {
            epoch,
            backoff_until_ms,
        })?;
        self.fence_sessions(profile_id, epoch);
        Ok(())
    }

    /// An account that signs in serves no new session. Its running worker is not judged.
    pub fn set_signing_in(&mut self, profile_id: AccountProfileId, signing_in: bool) {
        if signing_in {
            self.signing_in.insert(profile_id);
        } else {
            self.signing_in.remove(&profile_id);
        }
    }

    pub fn begin_stop(
        &mut self,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        self.door_mut(profile_id)?
            .transition(RuntimeEvent::Stop { epoch })?;
        self.fence_sessions(profile_id, epoch);
        Ok(())
    }

    pub fn finish_stop(
        &mut self,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        self.door_mut(profile_id)?
            .transition(RuntimeEvent::Stopped { epoch })
    }

    /// Record a clean shutdown once the supervisor has stopped the child.
    pub fn stop_door(
        &mut self,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        self.begin_stop(profile_id, epoch)?;
        self.finish_stop(profile_id, epoch)
    }

    fn fence_sessions(&mut self, profile_id: AccountProfileId, epoch: DoorEpoch) {
        for pin in self.sessions.values_mut() {
            let on_epoch = match *pin {
                SessionPin::Live {
                    profile_id: pinned,
                    epoch: at,
                }
                | SessionPin::Starting {
                    profile_id: pinned,
                    epoch: at,
                    ..
                } => pinned == profile_id && at == epoch,
                SessionPin::NeedsRestorePinned { .. } => false,
            };
            if on_epoch {
                *pin = SessionPin::NeedsRestorePinned { profile_id };
            }
        }
    }

    /// What selection may assume about this profile's door now. A profile with no
    /// door yet starts one on demand.
    pub fn door_availability(&self, profile_id: AccountProfileId) -> DoorAvailability {
        if self.signing_in.contains(&profile_id) {
            return DoorAvailability {
                serves_new_sessions: false,
                cooldown_until_ms: None,
            };
        }
        self.doors
            .get(&profile_id)
            .map_or_else(RuntimeState::initial, |door| door.state)
            .new_session_availability(self.now_ms())
    }

    fn ready_home(
        &self,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<&ClaudeProfileHome, Error> {
        let door = self.doors.get(&profile_id).ok_or(Error::DoorUnavailable)?;
        if !door.state.is_epoch_alive(epoch) {
            return Err(Error::StaleDoorEpoch {
                expected: door.state.current_epoch(),
                observed: epoch,
            });
        }
        Ok(&door.home)
    }

    fn check_pin_owner(
        &self,
        session: &SessionRef,
        requested: AccountProfileId,
    ) -> Result<(), Error> {
        match self.sessions.get(session) {
            Some(pin) if pin.profile_id() != requested => Err(Error::PinnedProfileMismatch {
                session: session.clone(),
                pinned: pin.profile_id(),
                requested,
            }),
            Some(_) | None => Ok(()),
        }
    }

    /// A create enters only an unknown session; a restore enters only its own
    /// session, unknown after a cold Host start or fenced after a crash. Neither
    /// replaces a starting or live pin.
    fn check_session_entry(
        &self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        mode: &LaunchMode,
    ) -> Result<(), Error> {
        self.check_pin_owner(session, profile_id)?;
        let allowed = match (mode, self.sessions.get(session)) {
            (LaunchMode::Create, None) => true,
            (
                LaunchMode::RestorePinned { session: expected },
                None | Some(SessionPin::NeedsRestorePinned { .. }),
            ) => expected == session,
            (
                LaunchMode::Create,
                Some(
                    SessionPin::Starting { .. }
                    | SessionPin::Live { .. }
                    | SessionPin::NeedsRestorePinned { .. },
                ),
            )
            | (
                LaunchMode::RestorePinned { .. },
                Some(SessionPin::Starting { .. } | SessionPin::Live { .. }),
            ) => false,
        };
        if allowed {
            Ok(())
        } else {
            Err(fenced(session, profile_id))
        }
    }

    /// The door the Host starts at boot, before any session exists: a starting or
    /// ready door for the same home is reused, otherwise a new epoch starts. No
    /// session is bound, so nothing can dispatch on it until a session confirms.
    pub fn prepare_startup_door(&mut self, home: &ClaudeProfileHome) -> Result<DoorEpoch, Error> {
        match self.doors.get(&home.profile_id) {
            Some(door) if &door.home != home => Err(Error::InvalidProfileDirectory {
                reason: "profile home changed on restart",
            }),
            Some(Door {
                state: RuntimeState::Starting { epoch } | RuntimeState::Ready { epoch },
                ..
            }) => Ok(*epoch),
            Some(Door {
                state:
                    RuntimeState::Stopped { .. }
                    | RuntimeState::Unhealthy { .. }
                    | RuntimeState::Stopping { .. },
                ..
            })
            | None => self.start_door(home),
        }
    }

    /// The boot worker for this epoch initialized: the door becomes ready. Only a
    /// create specification for the door's own home and current epoch confirms it.
    pub fn confirm_startup_door(&mut self, spec: &ClaudeLaunchSpec) -> Result<(), Error> {
        let epoch = spec.epoch;
        let door = self.door_mut(spec.profile_id)?;
        if spec.mode != LaunchMode::Create || !spec.matches_home(&door.home) {
            return Err(Error::DoorUnavailable);
        }
        match door.state {
            RuntimeState::Starting { epoch: current } if current == epoch => {
                door.transition(RuntimeEvent::Started { epoch })
            }
            RuntimeState::Ready { epoch: current } if current == epoch => Ok(()),
            state @ (RuntimeState::Starting { .. }
            | RuntimeState::Ready { .. }
            | RuntimeState::Stopped { .. }
            | RuntimeState::Unhealthy { .. }
            | RuntimeState::Stopping { .. }) => Err(Error::StaleDoorEpoch {
                expected: state.current_epoch(),
                observed: epoch,
            }),
        }
    }

    /// Phase one of a session launch: place the session on its profile's door
    /// without declaring any worker ready. A starting or ready door for the same
    /// home is joined; a stopped or recovered door starts a new epoch. The session
    /// cannot dispatch until `confirm_door_ready` succeeds for this epoch.
    pub fn prepare_session_door(
        &mut self,
        home: &ClaudeProfileHome,
        session: &SessionRef,
        mode: &LaunchMode,
    ) -> Result<DoorEpoch, Error> {
        let profile_id = home.profile_id;
        self.check_session_entry(session, profile_id, mode)?;
        let epoch = match self.doors.get(&profile_id) {
            Some(door) if &door.home != home => {
                return Err(Error::InvalidProfileDirectory {
                    reason: "profile home changed on restart",
                });
            }
            Some(Door {
                state: RuntimeState::Starting { epoch } | RuntimeState::Ready { epoch },
                ..
            }) => *epoch,
            Some(Door {
                state:
                    RuntimeState::Stopped { .. }
                    | RuntimeState::Unhealthy { .. }
                    | RuntimeState::Stopping { .. },
                ..
            })
            | None => self.start_door(home)?,
        };
        self.sessions.insert(
            session.clone(),
            SessionPin::Starting {
                profile_id,
                epoch,
                purpose: mode.into(),
            },
        );
        Ok(epoch)
    }

    /// Phase two: the worker for this epoch initialized and the session exists in
    /// it. Only now does the door become ready and the session dispatchable.
    pub fn confirm_door_ready(
        &mut self,
        session: &SessionRef,
        spec: &ClaudeLaunchSpec,
    ) -> Result<ClaudeEpochLivenessHandle, Error> {
        let (profile_id, epoch) = (spec.profile_id, spec.epoch);
        let prepared = SessionPin::Starting {
            profile_id,
            epoch,
            purpose: (&spec.mode).into(),
        };
        if self.sessions.get(session) != Some(&prepared) {
            return Err(fenced(session, profile_id));
        }
        let mode_matches = match &spec.mode {
            LaunchMode::Create => true,
            LaunchMode::RestorePinned { session: expected } => expected == session,
        };
        let door = self.door_mut(profile_id)?;
        if !mode_matches || !spec.matches_home(&door.home) {
            return Err(fenced(session, profile_id));
        }
        match door.state {
            RuntimeState::Starting { epoch: current } if current == epoch => {
                door.transition(RuntimeEvent::Started { epoch })?;
            }
            RuntimeState::Ready { epoch: current } if current == epoch => {}
            state @ (RuntimeState::Starting { .. }
            | RuntimeState::Ready { .. }
            | RuntimeState::Stopped { .. }
            | RuntimeState::Unhealthy { .. }
            | RuntimeState::Stopping { .. }) => {
                return Err(Error::StaleDoorEpoch {
                    expected: state.current_epoch(),
                    observed: epoch,
                });
            }
        }
        let handle = ClaudeEpochLivenessHandle {
            expected: epoch,
            ready: door.ready.clone(),
        };
        self.sessions
            .insert(session.clone(), SessionPin::Live { profile_id, epoch });
        Ok(handle)
    }

    /// The worker, or this session inside it, failed to start. A still-starting
    /// epoch becomes unhealthy with backoff and fences every session waiting on it;
    /// a door another session already confirmed stays up. Either way this session
    /// can only come back by restoring onto its pinned profile.
    pub fn fail_door_start(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        if !matches!(
            self.sessions.get(session),
            Some(SessionPin::Starting { profile_id: pinned, epoch: at, .. })
                if *pinned == profile_id && *at == epoch
        ) {
            return Err(fenced(session, profile_id));
        }
        let starting = matches!(
            self.door_mut(profile_id)?.state,
            RuntimeState::Starting { epoch: current } if current == epoch
        );
        if starting {
            self.on_door_crashed(profile_id, epoch)?;
        }
        self.sessions.insert(
            session.clone(),
            SessionPin::NeedsRestorePinned { profile_id },
        );
        Ok(())
    }

    pub fn attach_pinned_session(
        &mut self,
        session: SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        self.ready_home(profile_id, epoch)?;
        self.check_pin_owner(&session, profile_id)?;
        if self.sessions.contains_key(&session) {
            return Err(fenced(&session, profile_id));
        }
        self.sessions
            .insert(session, SessionPin::Live { profile_id, epoch });
        Ok(())
    }

    /// Place a session about to be loaded on its pinned profile's ready worker: one
    /// unknown after a cold Host start, or fenced by a crash. It cannot dispatch
    /// until `confirm_load`.
    pub fn begin_load(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        let home = self.ready_home(profile_id, epoch)?.clone();
        let mode = LaunchMode::RestorePinned {
            session: session.clone(),
        };
        self.prepare_session_door(&home, session, &mode).map(|_| ())
    }

    /// The worker loaded the session: it dispatches on this epoch from now on.
    pub fn confirm_load(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        self.ready_home(profile_id, epoch)?;
        let loading = SessionPin::Starting {
            profile_id,
            epoch,
            purpose: LaunchPurpose::RestorePinned,
        };
        if self.sessions.get(session) != Some(&loading) {
            return Err(fenced(session, profile_id));
        }
        self.sessions
            .insert(session.clone(), SessionPin::Live { profile_id, epoch });
        Ok(())
    }

    /// The session ended: nothing about it is remembered here.
    pub fn close_session(&mut self, session: &SessionRef) {
        self.sessions.remove(session);
    }

    /// Every session any worker holds or is starting, in a stable order.
    pub fn active_sessions(&self) -> Vec<SessionRef> {
        self.sessions
            .iter()
            .filter(|(_, pin)| matches!(pin, SessionPin::Live { .. } | SessionPin::Starting { .. }))
            .map(|(session, _)| session.clone())
            .collect()
    }

    /// The same sessions, grouped by the profile whose worker holds them.
    pub fn active_sessions_by_profile(&self) -> BTreeMap<AccountProfileId, Vec<SessionRef>> {
        let mut held = BTreeMap::<_, Vec<_>>::new();
        for (session, pin) in &self.sessions {
            match pin {
                SessionPin::Live { profile_id, .. } | SessionPin::Starting { profile_id, .. } => {
                    held.entry(*profile_id).or_default().push(session.clone());
                }
                SessionPin::NeedsRestorePinned { .. } => {}
            }
        }
        held
    }

    pub fn validate_prompt_dispatch(
        &self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        if self.sessions.get(session) != Some(&SessionPin::Live { profile_id, epoch }) {
            return Err(fenced(session, profile_id));
        }
        self.ready_home(profile_id, epoch).map(|_| ())
    }

    pub fn validate_warm_dispatch(
        &self,
        session: &SessionRef,
        profile_id: AccountProfileId,
    ) -> Result<(), Error> {
        let epoch = self
            .doors
            .get(&profile_id)
            .ok_or_else(|| fenced(session, profile_id))?
            .state
            .current_epoch();
        self.validate_prompt_dispatch(session, profile_id, epoch)
    }

    /// Relaunch a fenced session on its own pinned profile and the door's current epoch.
    pub fn restore_pinned_session(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
        build: impl FnOnce(LaunchMode) -> Result<ClaudeLaunchSpec, Error>,
    ) -> Result<ClaudeLaunchSpec, Error> {
        self.check_pin_owner(session, profile_id)?;
        let home = self.ready_home(profile_id, epoch)?.clone();
        if self.sessions.get(session) != Some(&SessionPin::NeedsRestorePinned { profile_id }) {
            return Err(fenced(session, profile_id));
        }
        let mode = LaunchMode::RestorePinned {
            session: session.clone(),
        };
        let spec = build(mode.clone())?;
        if spec.epoch != epoch || spec.mode != mode || !spec.matches_home(&home) {
            return Err(fenced(session, profile_id));
        }
        self.sessions
            .insert(session.clone(), SessionPin::Live { profile_id, epoch });
        Ok(spec)
    }
}

#[cfg(test)]
#[path = "lifecycle_test.rs"]
mod tests;

#[cfg(test)]
#[path = "lifecycle_session_door_test.rs"]
mod session_door_tests;
