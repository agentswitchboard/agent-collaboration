#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The S4b run machine, one to one with the run states on the schedules page: a run is sent to
//! its Mac, retried at the next three five-minute marks when it cannot start (owner,
//! 19 November), then missed; once its turn is accepted it finishes, fails, or times out after
//! the timeout frozen onto it, without the session being stopped. Pure: time comes in through
//! the context; sending and alarms are effects the driver performs.
use crate::s4b_run_model::{
    MissedReason, RunFailureSummary, ScheduleRunId, ScheduleRunRecord, ScheduleRunState,
    StartAttempt, StartFailureReason,
};
use crate::s4b_schedule_model::ScheduleRefusal;
use central_engine_model::{
    Context, EngineTime, EventTag, Machine, MachineKind, StateTag, Transition, TransitionError,
    next_five_minute_mark,
};
use workspace_ids::{AutomationId, SessionRef};
use workspace_model::PostText;

pub struct ScheduleRunMachine;

impl StateTag for ScheduleRunRecord {
    fn state_tag(&self) -> &'static str {
        match self.state {
            ScheduleRunState::Due {} => "due",
            ScheduleRunState::Starting { .. } => "starting",
            ScheduleRunState::Retrying { .. } => "retrying",
            ScheduleRunState::Running { .. } => "running",
            ScheduleRunState::Finished { .. } => "finished",
            ScheduleRunState::TimedOut { .. } => "timed_out",
            ScheduleRunState::Failed { .. } => "failed",
            ScheduleRunState::Missed { .. } => "missed",
        }
    }
    fn is_terminal(&self) -> bool {
        self.state.ended_at().is_some()
    }
}

/// Whether the run's Mac holds a live link to Central when a try is due.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacConnection {
    Connected,
    Offline,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScheduleRunEvent {
    /// The driver takes up a newly recorded run.
    DispatchAttempt { mac: MacConnection },
    /// The Router reports the session accepted the turn for this try.
    TurnAccepted { attempt: StartAttempt },
    /// The Router reports the turn could not start for this try.
    StartRejected {
        attempt: StartAttempt,
        reason: StartFailureReason,
    },
    /// The alarm for the next retry went off.
    RetryDue {
        mark: EngineTime,
        mac: MacConnection,
    },
    /// The Router reports the turn ended.
    TurnFinished,
    /// The Router reports the turn failed.
    TurnFailed { reason: RunFailureSummary },
    /// The alarm for the run's timeout went off.
    TimeoutDue { at: EngineTime },
}

impl EventTag for ScheduleRunEvent {
    fn event_tag(&self) -> &'static str {
        match self {
            Self::DispatchAttempt { .. } => "dispatch_attempt",
            Self::TurnAccepted { .. } => "turn_accepted",
            Self::StartRejected { .. } => "start_rejected",
            Self::RetryDue { .. } => "retry_due",
            Self::TurnFinished => "turn_finished",
            Self::TurnFailed { .. } => "turn_failed",
            Self::TimeoutDue { .. } => "timeout_due",
        }
    }
}

/// What the Mac's Router is asked to do for one try: prompt the session with the frozen text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunStart {
    pub run_id: ScheduleRunId,
    pub schedule_id: AutomationId,
    pub target: SessionRef,
    pub instruction_text: PostText,
    pub attempt: StartAttempt,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScheduleRunEffect {
    SendStartToMac(RunStart),
    ScheduleRetryAt(EngineTime),
    ScheduleTimeoutAt(EngineTime),
    /// The run needs no alarm. A timed-out session is never stopped (owner, 19 November).
    ClearSchedule,
}

type Step = Result<(ScheduleRunRecord, Vec<ScheduleRunEffect>), TransitionError<ScheduleRefusal>>;

impl Machine for ScheduleRunMachine {
    const KIND: MachineKind = MachineKind("s4b_schedule_run");
    type State = ScheduleRunRecord;
    type Event = ScheduleRunEvent;
    type Effect = ScheduleRunEffect;
    type Error = ScheduleRefusal;

    fn transition(
        run: &ScheduleRunRecord,
        event: ScheduleRunEvent,
        context: &mut Context<'_>,
    ) -> Step {
        if run.is_terminal() {
            return Err(TransitionError::NotAllowed {
                state: run.state_tag(),
                event: event.event_tag(),
            });
        }
        let now = context.now;
        let (state, retry_count, effect) = match (&run.state, event) {
            (ScheduleRunState::Due {}, ScheduleRunEvent::DispatchAttempt { mac }) => {
                if now < run.due_at {
                    return Err(TransitionError::Stale);
                }
                try_start(run, StartAttempt::AT_MARK, mac, now)?
            }
            (
                ScheduleRunState::Starting { attempt },
                ScheduleRunEvent::TurnAccepted { attempt: reported },
            ) => {
                if reported != *attempt {
                    return Err(TransitionError::Stale);
                }
                // The timeout counts from acceptance; time spent waiting to start is not charged.
                let timeout_at = now
                    .checked_add_signed(run.effective_timeout.duration())
                    .ok_or_else(|| domain(ScheduleRefusal::out_of_range("timeoutAt")))?;
                (
                    ScheduleRunState::Running {
                        started_at: now,
                        timeout_at,
                    },
                    run.retry_count,
                    ScheduleRunEffect::ScheduleTimeoutAt(timeout_at),
                )
            }
            (
                ScheduleRunState::Starting { attempt },
                ScheduleRunEvent::StartRejected {
                    attempt: reported,
                    reason,
                },
            ) => {
                if reported != *attempt {
                    return Err(TransitionError::Stale);
                }
                retry_or_miss(*attempt, reason, now, now)?
            }
            (
                ScheduleRunState::Retrying {
                    retries_used,
                    next_retry_at,
                    ..
                },
                ScheduleRunEvent::RetryDue { mark, mac },
            ) => {
                if mark != *next_retry_at || now < *next_retry_at {
                    return Err(TransitionError::Stale);
                }
                try_start(run, *retries_used, mac, mark.max(now))?
            }
            (ScheduleRunState::Running { started_at, .. }, ScheduleRunEvent::TurnFinished) => (
                ScheduleRunState::Finished {
                    started_at: *started_at,
                    finished_at: now,
                },
                run.retry_count,
                ScheduleRunEffect::ClearSchedule,
            ),
            (
                ScheduleRunState::Running { started_at, .. },
                ScheduleRunEvent::TurnFailed { reason },
            ) => (
                ScheduleRunState::Failed {
                    started_at: *started_at,
                    finished_at: now,
                    reason,
                },
                run.retry_count,
                ScheduleRunEffect::ClearSchedule,
            ),
            (
                ScheduleRunState::Running {
                    started_at,
                    timeout_at,
                },
                ScheduleRunEvent::TimeoutDue { at },
            ) => {
                if at != *timeout_at || now < *timeout_at {
                    return Err(TransitionError::Stale);
                }
                (
                    ScheduleRunState::TimedOut {
                        started_at: *started_at,
                        timed_out_at: now,
                    },
                    run.retry_count,
                    ScheduleRunEffect::ClearSchedule,
                )
            }
            // A report or alarm for another state, a duplicate, or one from an older try.
            (
                ScheduleRunState::Due {}
                | ScheduleRunState::Starting { .. }
                | ScheduleRunState::Retrying { .. }
                | ScheduleRunState::Running { .. }
                | ScheduleRunState::Finished { .. }
                | ScheduleRunState::TimedOut { .. }
                | ScheduleRunState::Failed { .. }
                | ScheduleRunState::Missed { .. },
                ScheduleRunEvent::DispatchAttempt { .. }
                | ScheduleRunEvent::TurnAccepted { .. }
                | ScheduleRunEvent::StartRejected { .. }
                | ScheduleRunEvent::RetryDue { .. }
                | ScheduleRunEvent::TurnFinished
                | ScheduleRunEvent::TurnFailed { .. }
                | ScheduleRunEvent::TimeoutDue { .. },
            ) => return Err(TransitionError::Stale),
        };
        let mut next = run.clone();
        next.state = state;
        next.retry_count = retry_count;
        next.updated_at = now.max(run.updated_at);
        next.check().map_err(domain)?;
        Ok((next, vec![effect]))
    }

    fn transitions() -> &'static [Transition] {
        TRANSITIONS
    }

    fn next_due(run: &ScheduleRunRecord) -> Option<EngineTime> {
        match run.state {
            ScheduleRunState::Due {} => Some(run.due_at),
            ScheduleRunState::Retrying { next_retry_at, .. } => Some(next_retry_at),
            ScheduleRunState::Running { timeout_at, .. } => Some(timeout_at),
            ScheduleRunState::Starting { .. }
            | ScheduleRunState::Finished { .. }
            | ScheduleRunState::TimedOut { .. }
            | ScheduleRunState::Failed { .. }
            | ScheduleRunState::Missed { .. } => None,
        }
    }
}

type Moved = (ScheduleRunState, StartAttempt, ScheduleRunEffect);

fn domain(refusal: ScheduleRefusal) -> TransitionError<ScheduleRefusal> {
    TransitionError::Domain(refusal)
}

/// One try at `attempt`: sent when the Mac is connected, otherwise counted as a failed try.
fn try_start(
    run: &ScheduleRunRecord,
    attempt: StartAttempt,
    mac: MacConnection,
    from: EngineTime,
) -> Result<Moved, TransitionError<ScheduleRefusal>> {
    match mac {
        MacConnection::Connected => Ok((
            ScheduleRunState::Starting { attempt },
            attempt,
            ScheduleRunEffect::SendStartToMac(RunStart {
                run_id: run.run_id.clone(),
                schedule_id: run.schedule_id.clone(),
                target: run.target.clone(),
                instruction_text: run.instruction_text.clone(),
                attempt,
            }),
        )),
        MacConnection::Offline => {
            retry_or_miss(attempt, StartFailureReason::MacOffline, from, from)
        }
    }
}

/// After the try at `attempt` failed: the next try at the next five-minute mark, or missed
/// once the three retries are used.
fn retry_or_miss(
    attempt: StartAttempt,
    reason: StartFailureReason,
    from: EngineTime,
    now: EngineTime,
) -> Result<Moved, TransitionError<ScheduleRefusal>> {
    match attempt.next() {
        Some(retries_used) => {
            let next_retry_at = next_five_minute_mark(from)
                .map_err(|_| domain(ScheduleRefusal::out_of_range("nextRetryAt")))?;
            Ok((
                ScheduleRunState::Retrying {
                    retries_used,
                    next_retry_at,
                    last_reason: reason,
                },
                retries_used,
                ScheduleRunEffect::ScheduleRetryAt(next_retry_at),
            ))
        }
        None => Ok((
            ScheduleRunState::Missed {
                missed_at: now,
                reason: MissedReason::from(reason),
            },
            attempt,
            ScheduleRunEffect::ClearSchedule,
        )),
    }
}

macro_rules! edges {
    ($($from:literal $event:literal $to:literal $terminal:literal;)+) => {
        &[$(Transition { from: $from, event: $event, to: $to, terminal: $terminal }),+]
    };
}

const TRANSITIONS: &[Transition] = edges! {
    "due" "dispatch_attempt" "starting" false;
    "due" "dispatch_attempt" "retrying" false;
    "starting" "turn_accepted" "running" false;
    "starting" "start_rejected" "retrying" false;
    "starting" "start_rejected" "missed" true;
    "retrying" "retry_due" "starting" false;
    "retrying" "retry_due" "retrying" false;
    "retrying" "retry_due" "missed" true;
    "running" "turn_finished" "finished" true;
    "running" "turn_failed" "failed" true;
    "running" "timeout_due" "timed_out" true;
};

#[cfg(test)]
#[path = "s4b_run_machine_test.rs"]
mod tests;

#[cfg(test)]
#[path = "s4b_run_machine_property_test.rs"]
mod property_tests;
