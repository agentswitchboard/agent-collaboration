//! Per-profile Claude worker doors and the prompt fence that pins each session to one door.
use crate::{ClaudeAdapterError as Error, ClaudeLaunchSpec, ClaudeProfileHome};
use router_clock::RuntimeClock;
use state_machine_core::{StateMachine, TransitionError};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use switchboard_account_contracts::{
    AccountProfileId, DoorEpoch, EpochBoundAppServerLiveness, LaunchMode,
};
use switchboard_account_machines::{ProfileRuntimeLifecycleMachine, RuntimeEvent, RuntimeState};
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionPin {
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
            Self::Live { profile_id, .. } | Self::NeedsRestorePinned { profile_id } => profile_id,
        }
    }
}

pub struct ClaudeDoorLifecycleOwner {
    clock: Arc<dyn RuntimeClock>,
    crash_backoff_ms: i64,
    doors: BTreeMap<AccountProfileId, Door>,
    sessions: BTreeMap<SessionRef, SessionPin>,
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
            if *pin == (SessionPin::Live { profile_id, epoch }) {
                *pin = SessionPin::NeedsRestorePinned { profile_id };
            }
        }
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

    /// Reuse the live door for this exact home, or start and ready a new epoch.
    pub fn bind_probed_door(&mut self, home: &ClaudeProfileHome) -> Result<DoorEpoch, Error> {
        if let Some(door) = self.doors.get(&home.profile_id) {
            let epoch = door.state.current_epoch();
            if door.state.is_epoch_alive(epoch) && &door.home == home {
                return Ok(epoch);
            }
        }
        let epoch = self.start_door(home)?;
        self.mark_ready(home.profile_id, epoch)?;
        Ok(epoch)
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

    /// Register a durable pin after a cold Host start. Never replace a live or conflicting pin.
    fn require_pinned_restore(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
    ) -> Result<(), Error> {
        self.check_pin_owner(session, profile_id)?;
        let pin = self
            .sessions
            .entry(session.clone())
            .or_insert(SessionPin::NeedsRestorePinned { profile_id });
        if *pin != (SessionPin::NeedsRestorePinned { profile_id }) {
            return Err(fenced(session, profile_id));
        }
        Ok(())
    }

    /// Apply the specification only to its ready door and exact session.
    pub fn bind_session_launch(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        spec: ClaudeLaunchSpec,
    ) -> Result<ClaudeLaunchSpec, Error> {
        if spec.profile_id != profile_id {
            return Err(Error::PinnedProfileMismatch {
                session: session.clone(),
                pinned: profile_id,
                requested: spec.profile_id,
            });
        }
        let epoch = spec.epoch;
        match &spec.mode {
            LaunchMode::Create => {
                if !spec.matches_home(self.ready_home(profile_id, epoch)?) {
                    return Err(fenced(session, profile_id));
                }
                self.attach_pinned_session(session.clone(), profile_id, epoch)?;
                Ok(spec)
            }
            LaunchMode::RestorePinned { session: expected } => {
                if session != expected {
                    return Err(fenced(session, profile_id));
                }
                self.require_pinned_restore(session, profile_id)?;
                self.restore_pinned_session(session, profile_id, epoch, |_| Ok(spec))
            }
        }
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
