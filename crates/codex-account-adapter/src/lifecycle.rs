use crate::{
    CodexAdapterError as Error, CodexLaunchSpec, ProfileHomeSpec,
    wire::{AccountUpdateSignal, CodexWireNotification, invalid, map_rate_limits_updated},
};
use router_clock::RuntimeClock;
use state_machine_core::{StateMachine, TransitionError};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use switchboard_account_contracts::{
    AccountProfileId, DoorEpoch, EpochBoundAppServerLiveness, LaunchMode, ProfileQuotaHealth,
    QuotaUpdateKind,
};
use switchboard_account_machines::{
    AccountHealth, AccountHealthAndSelectionMachine, AccountHealthEffect, DoorAvailability,
    HealthEvent, ProfileRuntimeLifecycleMachine, RuntimeEvent, RuntimeState,
};
use workspace_ids::SessionRef;

pub struct CodexEpochLivenessHandle {
    expected: DoorEpoch,
    ready: Arc<AtomicU64>,
}
impl EpochBoundAppServerLiveness for CodexEpochLivenessHandle {
    fn expected_epoch(&self) -> DoorEpoch {
        self.expected
    }
    fn is_alive(&self) -> bool {
        self.expected.value() != 0 && self.ready.load(Ordering::Acquire) == self.expected.value()
    }
}

struct Door {
    home: ProfileHomeSpec,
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
                    Error::TransportUnavailable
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
#[derive(PartialEq, Eq)]
enum SessionPin {
    Live {
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    },
    NeedsRestorePinned {
        profile_id: AccountProfileId,
    },
}

pub struct AppServerLifecycleOwner {
    clock: Arc<dyn RuntimeClock>,
    crash_backoff_ms: i64,
    signed_out: BTreeSet<AccountProfileId>,
    doors: BTreeMap<AccountProfileId, Door>,
    sessions: BTreeMap<SessionRef, SessionPin>,
    health: BTreeMap<AccountProfileId, AccountHealth>,
}

fn fenced(session: &SessionRef, profile_id: AccountProfileId) -> Error {
    Error::PinnedSessionFenced {
        session: session.clone(),
        profile_id,
    }
}

impl AppServerLifecycleOwner {
    pub fn new(clock: Arc<dyn RuntimeClock>, crash_backoff: Duration) -> Self {
        Self {
            clock,
            // The reducer works in milliseconds. A positive sub-millisecond wait
            // must still fence an immediate restart.
            crash_backoff_ms: i64::try_from(crash_backoff.as_millis())
                .unwrap_or(i64::MAX)
                .max(1),
            signed_out: BTreeSet::new(),
            doors: BTreeMap::new(),
            sessions: BTreeMap::new(),
            health: BTreeMap::new(),
        }
    }

    /// What selection may assume about this profile's door now. A profile with no
    /// door yet starts one on demand.
    pub fn door_availability(&self, profile_id: AccountProfileId) -> DoorAvailability {
        self.doors
            .get(&profile_id)
            .map_or_else(RuntimeState::initial, |door| door.state)
            .new_session_availability(self.clock.utc_now().timestamp_millis())
    }

    /// Register the prepared home once. A restart cannot change its location or auth method.
    pub fn start_door(&mut self, home: &ProfileHomeSpec) -> Result<DoorEpoch, Error> {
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
        door.transition(RuntimeEvent::Spawn {
            now_ms: self.clock.utc_now().timestamp_millis(),
        })?;
        Ok(door.state.current_epoch())
    }

    fn door_mut(&mut self, profile_id: AccountProfileId) -> Result<&mut Door, Error> {
        self.doors
            .get_mut(&profile_id)
            .ok_or(Error::TransportUnavailable)
    }

    pub fn mark_ready(
        &mut self,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<CodexEpochLivenessHandle, Error> {
        let door = self.door_mut(profile_id)?;
        door.transition(RuntimeEvent::Started { epoch })?;
        Ok(CodexEpochLivenessHandle {
            expected: epoch,
            ready: door.ready.clone(),
        })
    }

    pub fn on_door_crashed(
        &mut self,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        let backoff_until_ms = self
            .clock
            .utc_now()
            .timestamp_millis()
            .saturating_add(self.crash_backoff_ms);
        self.door_mut(profile_id)?.transition(RuntimeEvent::Crash {
            epoch,
            backoff_until_ms,
        })?;
        self.fence_sessions(profile_id, epoch);
        Ok(())
    }

    /// Record a clean shutdown once the supervisor has stopped the child.
    pub fn stop_door(
        &mut self,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        let door = self.door_mut(profile_id)?;
        door.transition(RuntimeEvent::Stop { epoch })?;
        door.transition(RuntimeEvent::Stopped { epoch })?;
        self.fence_sessions(profile_id, epoch);
        Ok(())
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
    ) -> Result<&ProfileHomeSpec, Error> {
        let door = self
            .doors
            .get(&profile_id)
            .ok_or(Error::TransportUnavailable)?;
        if !door.state.is_epoch_alive(epoch) {
            return Err(Error::StaleDoorEpoch {
                expected: door.state.current_epoch(),
                observed: epoch,
            });
        }
        Ok(&door.home)
    }

    /// Bind a door whose live transport was just confirmed by the account registry.
    pub fn bind_probed_door(&mut self, home: &ProfileHomeSpec) -> Result<DoorEpoch, Error> {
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

    /// Register a durable pin after a cold Host start. Never replace a live or conflicting pin.
    fn require_pinned_restore(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
    ) -> Result<(), Error> {
        let expected = SessionPin::NeedsRestorePinned { profile_id };
        let pin = self
            .sessions
            .entry(session.clone())
            .or_insert(SessionPin::NeedsRestorePinned { profile_id });
        if *pin != expected {
            return Err(fenced(session, profile_id));
        }
        Ok(())
    }

    /// Apply the specification only to its probed door and exact session.
    pub fn bind_session_launch(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        spec: CodexLaunchSpec,
    ) -> Result<CodexLaunchSpec, Error> {
        let epoch = spec.door_epoch;
        match &spec.mode {
            LaunchMode::Create => {
                let home = self.ready_home(profile_id, epoch)?;
                if !spec.matches_home_spec(home, &spec.expected_skill_roots(home)?) {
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

    pub fn attach_pinned_session(
        &mut self,
        session: SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        self.ready_home(profile_id, epoch)?;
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

    pub fn restore_pinned_session(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
        build: impl FnOnce(LaunchMode) -> Result<CodexLaunchSpec, Error>,
    ) -> Result<CodexLaunchSpec, Error> {
        let home = self.ready_home(profile_id, epoch)?;
        if self.sessions.get(session) != Some(&SessionPin::NeedsRestorePinned { profile_id }) {
            return Err(fenced(session, profile_id));
        }
        let mode = LaunchMode::RestorePinned {
            session: session.clone(),
        };
        let spec = build(mode.clone())?;
        if spec.door_epoch != epoch
            || spec.mode != mode
            || !spec.matches_home_spec(home, &spec.expected_skill_roots(home)?)
        {
            return Err(fenced(session, profile_id));
        }
        self.sessions
            .insert(session.clone(), SessionPin::Live { profile_id, epoch });
        Ok(spec)
    }

    pub fn is_signed_out(&self, profile_id: AccountProfileId) -> bool {
        self.signed_out.contains(&profile_id)
    }

    /// Only a confirmed authenticated probe clears sign-out. A change hint cannot.
    pub fn mark_auth_observed(&mut self, profile_id: AccountProfileId) {
        self.signed_out.remove(&profile_id);
    }

    pub fn quota_health(&self, profile_id: AccountProfileId) -> Option<&ProfileQuotaHealth> {
        self.health.get(&profile_id)?.quota.as_ref()
    }

    pub fn apply_notification(
        &mut self,
        profile_id: AccountProfileId,
        notification: CodexWireNotification,
        observed_at_ms: i64,
    ) -> Result<Vec<AccountHealthEffect>, Error> {
        match notification {
            CodexWireNotification::LoginCompleted(done) => {
                if done.success && done.error.is_none() {
                    self.mark_auth_observed(profile_id);
                }
                Ok(Vec::new())
            }
            CodexWireNotification::RateLimits(update) => self.observe(
                profile_id,
                map_rate_limits_updated(*update, observed_at_ms)?,
                QuotaUpdateKind::SparseIncremental,
            ),
            CodexWireNotification::Account(AccountUpdateSignal::SignedOut) => {
                self.signed_out.insert(profile_id);
                Ok(Vec::new())
            }
            CodexWireNotification::Account(AccountUpdateSignal::AuthChanged)
            | CodexWireNotification::Other => Ok(Vec::new()),
        }
    }

    pub fn apply_full_quota(
        &mut self,
        profile_id: AccountProfileId,
        read: ProfileQuotaHealth,
    ) -> Result<Vec<AccountHealthEffect>, Error> {
        self.observe(profile_id, read, QuotaUpdateKind::AuthoritativeFull)
    }

    fn observe(
        &mut self,
        profile_id: AccountProfileId,
        quota: ProfileQuotaHealth,
        kind: QuotaUpdateKind,
    ) -> Result<Vec<AccountHealthEffect>, Error> {
        let current = self.health.entry(profile_id).or_default();
        let (next, effects) = AccountHealthAndSelectionMachine::observe(
            current,
            HealthEvent::Observe { quota, kind },
        )
        .ok_or_else(|| invalid("stale quota sample"))?;
        *current = next;
        Ok(effects)
    }
}

#[cfg(test)]
#[path = "lifecycle_test.rs"]
mod tests;
