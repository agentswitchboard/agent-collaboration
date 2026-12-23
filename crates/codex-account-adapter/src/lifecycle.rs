use crate::{
    CodexAdapterError as Error, CodexLaunchSpec,
    wire::{CodexWireNotification, invalid, map_rate_limits_updated},
};
use router_clock::RuntimeClock;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use switchboard_account_contracts::{
    AccountProfileId, DoorEpoch, EpochBoundAppServerLiveness, LaunchMode, ProfileQuotaHealth,
    QuotaUpdateKind,
};
use switchboard_account_machines::{
    AccountHealth, AccountHealthAndSelectionMachine, AccountHealthEffect, HealthEvent, RuntimeState,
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
    state: RuntimeState,
    ready: Arc<AtomicU64>,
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
    pub fn new(clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            clock,
            doors: BTreeMap::new(),
            sessions: BTreeMap::new(),
            health: BTreeMap::new(),
        }
    }

    pub fn start_door(&mut self, profile_id: AccountProfileId) -> Result<DoorEpoch, Error> {
        let door = self.doors.entry(profile_id).or_insert_with(|| Door {
            state: RuntimeState::initial(),
            ready: Arc::default(),
        });
        match door.state {
            RuntimeState::Stopped { .. } => {}
            RuntimeState::Unhealthy {
                backoff_until_ms, ..
            } if self.clock.utc_now().timestamp_millis() >= backoff_until_ms => {}
            RuntimeState::Starting { .. }
            | RuntimeState::Ready { .. }
            | RuntimeState::Stopping { .. }
            | RuntimeState::Unhealthy { .. } => return Err(Error::TransportUnavailable),
        }
        let epoch = door
            .state
            .current_epoch()
            .next()
            .ok_or(Error::TransportUnavailable)?;
        door.state = RuntimeState::Starting { epoch };
        Ok(epoch)
    }

    fn door_at(
        &mut self,
        profile_id: AccountProfileId,
        observed: DoorEpoch,
    ) -> Result<&mut Door, Error> {
        let door = self
            .doors
            .get_mut(&profile_id)
            .ok_or(Error::TransportUnavailable)?;
        let expected = door.state.current_epoch();
        if expected != observed {
            return Err(Error::StaleDoorEpoch { expected, observed });
        }
        Ok(door)
    }

    pub fn mark_ready(
        &mut self,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<CodexEpochLivenessHandle, Error> {
        let door = self.door_at(profile_id, epoch)?;
        if !matches!(door.state, RuntimeState::Starting { .. }) {
            return Err(Error::TransportUnavailable);
        }
        door.state = RuntimeState::Ready { epoch };
        door.ready.store(epoch.value(), Ordering::Release);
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
        let backoff_until_ms = self.clock.utc_now().timestamp_millis();
        let door = self.door_at(profile_id, epoch)?;
        if !matches!(
            door.state,
            RuntimeState::Starting { .. }
                | RuntimeState::Ready { .. }
                | RuntimeState::Stopping { .. }
        ) {
            return Err(Error::TransportUnavailable);
        }
        door.ready.store(0, Ordering::Release);
        door.state = RuntimeState::Unhealthy {
            last_epoch: epoch,
            backoff_until_ms,
        };
        for pin in self.sessions.values_mut() {
            if *pin == (SessionPin::Live { profile_id, epoch }) {
                *pin = SessionPin::NeedsRestorePinned { profile_id };
            }
        }
        Ok(())
    }

    fn require_ready(&self, profile_id: AccountProfileId, epoch: DoorEpoch) -> Result<(), Error> {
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
        Ok(())
    }

    pub fn attach_pinned_session(
        &mut self,
        session: SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        self.require_ready(profile_id, epoch)?;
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
        self.require_ready(profile_id, epoch)
    }

    pub fn restore_pinned_session(
        &mut self,
        session: &SessionRef,
        profile_id: AccountProfileId,
        epoch: DoorEpoch,
        build: impl FnOnce(LaunchMode) -> Result<CodexLaunchSpec, Error>,
    ) -> Result<CodexLaunchSpec, Error> {
        self.require_ready(profile_id, epoch)?;
        let pin = self
            .sessions
            .get_mut(session)
            .ok_or_else(|| fenced(session, profile_id))?;
        if *pin != (SessionPin::NeedsRestorePinned { profile_id }) {
            return Err(fenced(session, profile_id));
        }
        let mode = LaunchMode::RestorePinned {
            session: session.clone(),
        };
        let spec = build(mode.clone())?;
        if spec.door_epoch != epoch || spec.mode != mode || !spec.matches_profile(profile_id) {
            return Err(fenced(session, profile_id));
        }
        *pin = SessionPin::Live { profile_id, epoch };
        Ok(spec)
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
            CodexWireNotification::RateLimits(update) => self.observe(
                profile_id,
                map_rate_limits_updated(*update, observed_at_ms)?,
                QuotaUpdateKind::SparseIncremental,
            ),
            CodexWireNotification::Account(_) | CodexWireNotification::Other => Ok(Vec::new()),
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
