use crate::{
    CodexAdapterError as Error, CodexLaunchSpec, ProfileHomeSpec,
    wire::{AccountUpdateSignal, CodexWireNotification, invalid, map_rate_limits_updated},
};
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
    AccountProfileId, DoorEpoch, EpochBoundAppServerLiveness, LaunchMode, ProfileQuotaHealth,
    QuotaUpdateKind, SessionFenceError, SessionLoadFences,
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
    /// Placed on its account's server, and closed to prompts until that is settled.
    Loading {
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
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
    fn profile_id(&self) -> AccountProfileId {
        match self {
            Self::Loading { profile_id, .. }
            | Self::Live { profile_id, .. }
            | Self::NeedsRestorePinned { profile_id } => *profile_id,
        }
    }
}

/// The lifecycle as the managed pool reaches it, behind the lock it shares with launches.
pub struct CodexLifecycleFences(pub Arc<Mutex<AppServerLifecycleOwner>>);

impl SessionLoadFences for CodexLifecycleFences {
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
            // A server that exited meanwhile already fenced the session.
            let _ = owner.fail_load(session, profile_id, epoch);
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

pub struct AppServerLifecycleOwner {
    clock: Arc<dyn RuntimeClock>,
    crash_backoff_ms: i64,
    signed_out: BTreeSet<AccountProfileId>,
    doors: BTreeMap<AccountProfileId, Door>,
    sessions: BTreeMap<SessionRef, SessionPin>,
    signing_in: BTreeSet<AccountProfileId>,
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
            signing_in: BTreeSet::new(),
            health: BTreeMap::new(),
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
            .new_session_availability(self.clock.utc_now().timestamp_millis())
    }

    /// An account that signs in serves no new session. Its running server is not judged.
    pub fn set_signing_in(&mut self, profile_id: AccountProfileId, signing_in: bool) {
        if signing_in {
            self.signing_in.insert(profile_id);
        } else {
            self.signing_in.remove(&profile_id);
        }
    }

    pub fn door_state(&self, profile_id: AccountProfileId) -> Option<RuntimeState> {
        self.doors.get(&profile_id).map(|door| door.state)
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

    /// The server did not start. Its door pauses, and is started anew.
    pub fn fail_door_start(
        &mut self,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        if self.door_state(profile_id) != Some(RuntimeState::Starting { epoch }) {
            return Err(Error::TransportUnavailable);
        }
        self.on_door_crashed(profile_id, epoch)
    }

    /// Place a session on its account's ready server. It cannot dispatch until
    /// `confirm_load`.
    pub fn begin_load(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        self.ready_home(profile_id, epoch)?;
        match self.sessions.get(session) {
            None => {}
            Some(pin @ SessionPin::NeedsRestorePinned { .. }) if pin.profile_id() == profile_id => {
            }
            Some(_) => return Err(fenced(session, profile_id)),
        }
        self.sessions
            .insert(session.clone(), SessionPin::Loading { profile_id, epoch });
        Ok(())
    }

    pub fn confirm_load(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        self.ready_home(profile_id, epoch)?;
        self.leave_loading(
            session,
            (profile_id, epoch),
            SessionPin::Live { profile_id, epoch },
        )
    }

    /// The session did not get its place. It can be placed again, on its own account.
    pub fn fail_load(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        let next = SessionPin::NeedsRestorePinned { profile_id };
        self.leave_loading(session, (profile_id, epoch), next)
    }

    fn leave_loading(
        &mut self,
        session: &SessionRef,
        (profile_id, epoch): (AccountProfileId, DoorEpoch),
        next: SessionPin,
    ) -> Result<(), Error> {
        match self.sessions.get_mut(session) {
            Some(pin) if *pin == (SessionPin::Loading { profile_id, epoch }) => {
                *pin = next;
                Ok(())
            }
            Some(_) | None => Err(fenced(session, profile_id)),
        }
    }

    /// The session ended: nothing about it is remembered here.
    pub fn close_session(&mut self, session: &SessionRef) {
        self.sessions.remove(session);
    }

    /// Every session any server holds, in a stable order.
    pub fn active_sessions(&self) -> Vec<SessionRef> {
        self.sessions
            .iter()
            .filter(|(_, pin)| !matches!(pin, SessionPin::NeedsRestorePinned { .. }))
            .map(|(session, _)| session.clone())
            .collect()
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
            if *pin == (SessionPin::Live { profile_id, epoch })
                || *pin == (SessionPin::Loading { profile_id, epoch })
            {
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

    /// The server answered under this launch: its door serves from now on. A launch made for
    /// another folder, socket or environment never opens it.
    pub fn confirm_startup(
        &mut self,
        profile_id: AccountProfileId,
        spec: &CodexLaunchSpec,
    ) -> Result<CodexEpochLivenessHandle, Error> {
        let home = &self.door_mut(profile_id)?.home;
        if spec.mode != LaunchMode::Create
            || !spec.matches_home_spec(home, &spec.expected_skill_roots(home)?)
        {
            return Err(Error::InvalidProfileDirectory {
                reason: "the launch belongs to another folder",
            });
        }
        self.mark_ready(profile_id, spec.door_epoch)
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
