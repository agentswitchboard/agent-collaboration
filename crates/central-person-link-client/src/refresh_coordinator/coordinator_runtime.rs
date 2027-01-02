//! Runs the coordinator machine: one detached flight, whose Keychain calls keep the refresh
//! lock on their own thread until they return, and the loads that callers make without it.

use std::{
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use router_clock::{ClockInstant, RuntimeClock, timeout_at};
use state_machine_core::StateMachine;
use tokio::sync::{Notify, futures::OwnedNotified, watch};

use super::{
    coordinator_machine::{
        RefreshCoordinatorEffect as Effect, RefreshCoordinatorEvent as Event,
        RefreshCoordinatorMachine as Machine, RefreshCoordinatorState as State,
    },
    lock_free_loads::{LoadEnd, LockFreeLoads},
    refresh_telemetry::{
        KeychainAction, RefreshFailure, log_keychain_timeout, log_late_keychain_call,
    },
};
use crate::{
    error::{FleetCredentialError, PersonLinkError},
    fleet_credential::{AccessDemand, FleetAccessGrant},
    refresh_lock::RefreshLockGuard,
};

/// How long one refresh may take, whatever its callers' deadlines are.
pub(crate) const DETACHED_REFRESH_BUDGET: Duration = Duration::from_secs(30);

pub(crate) type FlightOutcome = Result<Arc<FleetAccessGrant>, PersonLinkError>;

pub(crate) struct RefreshCoordinator {
    shared: Arc<CoordinatorShared>,
}

struct CoordinatorShared {
    /// Never held across an await or a Keychain call.
    cell: Mutex<CoordinatorCell>,
    late_op_settled: Arc<Notify>,
    idle: Arc<Notify>,
    lock_free_loads_ended: Arc<Notify>,
}

struct CoordinatorCell {
    state: State,
    flight: Option<ActiveFlight>,
    lock_free_loads: LockFreeLoads,
    last_ordinal: u64,
}

struct ActiveFlight {
    demand: AccessDemand,
    wait: FlightWait,
}

impl CoordinatorCell {
    fn next_ordinal(&mut self) -> u64 {
        self.last_ordinal += 1;
        self.last_ordinal
    }

    /// `None` when the machine refuses the event, which leaves the state as it was.
    fn transition(&mut self, event: Event) -> Option<Vec<Effect>> {
        let (next, effects) = Machine::transition(&self.state, event).ok()?;
        self.state = next;
        Some(effects)
    }
}

type Registered = Pin<Box<OwnedNotified>>;

/// Call this with the coordinator locked. The waiter then exists before any later change
/// can notify it, even when it is first polled after that notification.
fn register_waiter(notify: &Arc<Notify>) -> Registered {
    let mut notified = Box::pin(notify.clone().notified_owned());
    notified.as_mut().enable();
    notified
}

impl CoordinatorShared {
    fn lock(&self) -> MutexGuard<'_, CoordinatorCell> {
        self.cell.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `None` when the machine refuses the event, which leaves the state as it was.
    fn apply(&self, cell: &mut CoordinatorCell, event: Event) -> Option<Vec<Effect>> {
        let effects = cell.transition(event)?;
        self.wake_waiters(&effects);
        Some(effects)
    }

    /// `false` when the call finished first: its answer stands.
    fn gave_up_on(&self, op_id: u64) -> bool {
        let mut cell = self.lock();
        cell.lock_free_loads.timed_out(op_id)
            || self
                .apply(&mut cell, Event::BlockingOpTimedOut { op_id })
                .is_some()
    }

    fn wake_waiters(&self, effects: &[Effect]) {
        for effect in effects {
            match effect {
                Effect::WakeLateWaiters => self.late_op_settled.notify_waiters(),
                Effect::NotifyIdle => self.idle.notify_waiters(),
                // The caller that applied the event acts on these.
                Effect::SpawnDetachedFlight { .. }
                | Effect::JoinActiveFlight { .. }
                | Effect::LogLateSettlement { .. } => {}
            }
        }
    }
}

/// How a demand meets the coordinator's one flight.
pub(crate) enum FlightAdmission {
    /// This flight's outcome answers the demand.
    Answers(FlightWait),
    /// Another demand's flight is active. Read the saved login again once it settles.
    MustSettleFirst(FlightWait),
}

#[derive(Clone)]
pub(crate) struct FlightWait {
    outcome: watch::Receiver<Option<FlightOutcome>>,
    flight_deadline: ClockInstant,
}

impl FlightWait {
    /// The flight's outcome, or `Deadline` when the caller's own time ends first. Leaving
    /// early, or dropping this future, does not disturb the flight.
    pub(crate) async fn settled(
        mut self,
        clock: &dyn RuntimeClock,
        caller_deadline: ClockInstant,
    ) -> Result<FlightOutcome, PersonLinkError> {
        let settled = async {
            match self.outcome.wait_for(Option::is_some).await {
                Ok(outcome) => outcome.clone(),
                Err(_) => None,
            }
            // The flight ended without an outcome: its task panicked or its runtime stopped.
            .unwrap_or(Err(PersonLinkError::ConnectionState))
        };
        if caller_deadline >= self.flight_deadline {
            // The flight ends itself by then and knows more than "the deadline passed".
            return Ok(settled.await);
        }
        timeout_at(clock, caller_deadline, settled)
            .await
            .map_err(|_| PersonLinkError::Deadline)
    }
}

impl RefreshCoordinator {
    pub(crate) fn new() -> Self {
        Self {
            shared: Arc::new(CoordinatorShared {
                cell: Mutex::new(CoordinatorCell {
                    state: State::Idle {
                        late_blocking_op: None,
                    },
                    flight: None,
                    lock_free_loads: LockFreeLoads::default(),
                    last_ordinal: 0,
                }),
                late_op_settled: Arc::default(),
                idle: Arc::default(),
                lock_free_loads_ended: Arc::default(),
            }),
        }
    }

    /// Joins the active flight or starts one with `fly`. The flight is its own task, so it
    /// outlives every caller. Fails once a drain has closed admission.
    pub(crate) fn admit_or_join<Flight>(
        &self,
        clock: &Arc<dyn RuntimeClock>,
        demand: AccessDemand,
        fly: impl FnOnce(RefreshFlight) -> Flight,
    ) -> Result<FlightAdmission, PersonLinkError>
    where
        Flight: Future<Output = FlightOutcome> + Send + 'static,
    {
        let (flight, settlement, wait) = {
            let mut cell = self.shared.lock();
            let flight_id = cell.next_ordinal();
            let effects = self
                .shared
                .apply(&mut cell, Event::AdmitOrJoinFlight { flight_id })
                .ok_or(PersonLinkError::ConnectionState)?;
            let [
                Effect::SpawnDetachedFlight {
                    flight_id,
                    wait_late_op,
                },
            ] = effects.as_slice()
            else {
                let active = cell
                    .flight
                    .as_ref()
                    .ok_or(PersonLinkError::ConnectionState)?;
                let wait = active.wait.clone();
                return Ok(if demand.is_answered_by_refresh_for(&active.demand) {
                    FlightAdmission::Answers(wait)
                } else {
                    FlightAdmission::MustSettleFirst(wait)
                });
            };
            let (sender, outcome) = watch::channel(None);
            let deadline = clock.monotonic_now().after(DETACHED_REFRESH_BUDGET);
            let wait = FlightWait {
                outcome,
                flight_deadline: deadline,
            };
            cell.flight = Some(ActiveFlight {
                demand,
                wait: wait.clone(),
            });
            let flight = RefreshFlight {
                shared: self.shared.clone(),
                clock: clock.clone(),
                deadline,
                late_op: wait_late_op.map(|_| register_waiter(&self.shared.late_op_settled)),
            };
            let settlement = FlightSettlement {
                shared: self.shared.clone(),
                flight_id: *flight_id,
                sender,
                outcome: None,
            };
            (flight, settlement, wait)
        };
        // Spawned unlocked: a stopping runtime drops the task here, which settles the flight.
        let flying = fly(flight);
        tokio::spawn(async move {
            let mut settlement = settlement;
            settlement.outcome = Some(flying.await);
        });
        Ok(FlightAdmission::Answers(wait))
    }

    /// Loads the item without the refresh lock, beside whatever refresh runs, and waits for the
    /// answer until the caller's own `deadline`. A caller that leaves does not end the load.
    pub(crate) async fn load_without_lock<Answer: Send + 'static>(
        &self,
        clock: &dyn RuntimeClock,
        deadline: ClockInstant,
        load: impl FnOnce() -> Result<Answer, FleetCredentialError> + Send + 'static,
    ) -> Result<Answer, KeychainStepFailure> {
        let settlement = {
            let mut cell = self.shared.lock();
            let op_id = cell.next_ordinal();
            cell.lock_free_loads.started(op_id);
            KeychainCallSettlement::new(&self.shared, op_id, KeychainStep::LoadCredential)
        };
        run_keychain_call(settlement, None, clock, deadline, load).await
    }

    /// Refuses new flights from now on, then waits for the active flight and every Keychain
    /// call to end. `false` when one is still running at `deadline`.
    pub(crate) async fn drain(&self, clock: &dyn RuntimeClock, deadline: ClockInstant) -> bool {
        let (idle, loads_ended) = {
            let mut cell = self.shared.lock();
            let idle = register_waiter(&self.shared.idle);
            let loads_ended = (!cell.lock_free_loads.all_ended())
                .then(|| register_waiter(&self.shared.lock_free_loads_ended));
            self.shared.apply(&mut cell, Event::BeginDrain);
            (idle, loads_ended)
        };
        let everything_ended = async {
            idle.await;
            if let Some(loads_ended) = loads_ended {
                loads_ended.await;
            }
        };
        timeout_at(clock, deadline, everything_ended).await.is_ok()
    }
}

/// Settles the flight when its task ends, also by a panic or a dropped runtime.
struct FlightSettlement {
    shared: Arc<CoordinatorShared>,
    flight_id: u64,
    sender: watch::Sender<Option<FlightOutcome>>,
    outcome: Option<FlightOutcome>,
}

impl Drop for FlightSettlement {
    fn drop(&mut self) {
        let mut cell = self.shared.lock();
        cell.flight = None;
        self.sender.send_replace(self.outcome.take());
        self.shared.apply(
            &mut cell,
            Event::FlightSettled {
                flight_id: self.flight_id,
            },
        );
    }
}

/// The Keychain calls of a refresh. A caller also loads the item itself first, without the lock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KeychainStep {
    LoadCredential,
    MarkLoginRequired,
    SaveSuccessor,
}

impl KeychainStep {
    const fn entered(self, op_id: u64) -> Event {
        match self {
            Self::LoadCredential => Event::EnterBlockingLoad { op_id },
            Self::MarkLoginRequired | Self::SaveSuccessor => {
                Event::EnterSaving { save_op_id: op_id }
            }
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::LoadCredential => "load_credential",
            Self::MarkLoginRequired => "mark_login_required",
            Self::SaveSuccessor => "save_successor",
        }
    }

    pub(super) const fn late_str(self) -> &'static str {
        match self {
            Self::LoadCredential => "load_credential_late",
            Self::MarkLoginRequired => "mark_login_required_late",
            Self::SaveSuccessor => "save_successor_late",
        }
    }

    /// The failure of a call whose thread ended without an answer.
    const fn unanswered(self) -> FleetCredentialError {
        match self {
            Self::LoadCredential => FleetCredentialError::Read,
            Self::MarkLoginRequired | Self::SaveSuccessor => FleetCredentialError::Save,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KeychainStepFailure {
    /// The call still runs, holding the refresh lock if it was given it. What it did is not
    /// known yet.
    TimedOut,
    /// The call failed, or its thread ended without an answer.
    Refused(FleetCredentialError),
}

/// What the flight's own task may do with the coordinator.
pub(crate) struct RefreshFlight {
    shared: Arc<CoordinatorShared>,
    clock: Arc<dyn RuntimeClock>,
    deadline: ClockInstant,
    late_op: Option<Registered>,
}

impl RefreshFlight {
    pub(crate) fn clock(&self) -> &dyn RuntimeClock {
        self.clock.as_ref()
    }

    pub(crate) const fn deadline(&self) -> ClockInstant {
        self.deadline
    }

    /// Waits for the Keychain call an earlier flight gave up on, when there is one.
    pub(crate) async fn wait_for_late_keychain_call(&mut self) -> Result<(), PersonLinkError> {
        let Some(late_op) = self.late_op.take() else {
            return Ok(());
        };
        timeout_at(self.clock.as_ref(), self.deadline, late_op)
            .await
            .map_err(|_| {
                RefreshFailure {
                    step: "wait_late_keychain_io",
                    failure_kind: "late_io_timeout",
                    http_status: None,
                    keychain_action: KeychainAction::UnknownTimeout,
                }
                .log();
                PersonLinkError::Deadline
            })
    }

    /// Runs one Keychain call of this flight, for at most the flight's own time.
    pub(crate) async fn run_keychain_step<Answer: Send + 'static>(
        &self,
        step: KeychainStep,
        lock: &Arc<RefreshLockGuard>,
        call: impl FnOnce() -> Result<Answer, FleetCredentialError> + Send + 'static,
    ) -> Result<Answer, KeychainStepFailure> {
        let settlement = {
            let mut cell = self.shared.lock();
            let op_id = cell.next_ordinal();
            self.shared
                .apply(&mut cell, step.entered(op_id))
                .ok_or(KeychainStepFailure::Refused(step.unanswered()))?;
            KeychainCallSettlement::new(&self.shared, op_id, step)
        };
        let clock = self.clock.as_ref();
        run_keychain_call(settlement, Some(lock.clone()), clock, self.deadline, call).await
    }
}

/// Runs a recorded Keychain call on its own thread, which keeps `lock` until the call returns.
/// Gives up at `deadline`; the thread then runs on, and its end is logged as late.
async fn run_keychain_call<Answer: Send + 'static>(
    settlement: KeychainCallSettlement,
    lock: Option<Arc<RefreshLockGuard>>,
    clock: &dyn RuntimeClock,
    deadline: ClockInstant,
    call: impl FnOnce() -> Result<Answer, FleetCredentialError> + Send + 'static,
) -> Result<Answer, KeychainStepFailure> {
    let (shared, op_id, step) = (settlement.shared.clone(), settlement.op_id, settlement.step);
    let mut running = tokio::task::spawn_blocking(move || {
        // Locals drop in reverse: the lock is released before the call is settled, so
        // whoever the settlement wakes finds the lock free.
        let mut settlement = settlement;
        let _held_lock = lock;
        let answer = call();
        settlement.ended = answer.as_ref().map(|_| ()).map_err(|error| *error);
        answer
    });
    let answered = match timeout_at(clock, deadline, &mut running).await {
        Ok(answered) => answered,
        Err(_) if shared.gave_up_on(op_id) => {
            log_keychain_timeout(step);
            return Err(KeychainStepFailure::TimedOut);
        }
        // The call finished before the timeout was recorded, so its answer stands.
        Err(_) => running.await,
    };
    answered
        .unwrap_or(Err(step.unanswered()))
        .map_err(KeychainStepFailure::Refused)
}

/// Records on the Keychain call's own thread that the call ended, also when it panicked.
struct KeychainCallSettlement {
    shared: Arc<CoordinatorShared>,
    op_id: u64,
    step: KeychainStep,
    ended: Result<(), FleetCredentialError>,
}

impl KeychainCallSettlement {
    /// Call this with the coordinator locked, after recording that `op_id` started.
    fn new(shared: &Arc<CoordinatorShared>, op_id: u64, step: KeychainStep) -> Self {
        Self {
            shared: shared.clone(),
            op_id,
            step,
            ended: Err(step.unanswered()),
        }
    }
}

impl Drop for KeychainCallSettlement {
    fn drop(&mut self) {
        // Logged before the coordinator is unlocked or anyone is woken: whoever learns that
        // this call ended can also read how.
        let mut cell = self.shared.lock();
        if let Some(end) = cell.lock_free_loads.ended(self.op_id) {
            if end == LoadEnd::Late {
                log_late_keychain_call(self.step, self.ended);
            }
            if cell.lock_free_loads.all_ended() {
                self.shared.lock_free_loads_ended.notify_waiters();
            }
            return;
        }
        let effects = cell
            .transition(Event::BlockingOpFinished { op_id: self.op_id })
            .unwrap_or_default();
        if effects
            .iter()
            .any(|effect| matches!(effect, Effect::LogLateSettlement { .. }))
        {
            log_late_keychain_call(self.step, self.ended);
        }
        self.shared.wake_waiters(&effects);
    }
}

#[cfg(test)]
#[path = "coordinator_runtime_test.rs"]
mod tests;
