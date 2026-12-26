#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The S4b run machine, one to one with the run states on the schedules page: a run is sent to
//! its Mac, retried at the next three five-minute marks when it cannot start (owner,
//! 19 November), then missed; once its turn is accepted it finishes, fails, or times out after
//! the timeout frozen onto it, without the session being stopped. Pure: time comes in through
//! the context; sending and alarms are effects the driver performs.
use crate::s4b_run_model::{
    MissedReason, RunFailureSummary, ScheduleRunId, ScheduleRunRecord, ScheduleRunState,
    StartAttempt, StartFailureReason, retry_at_mark, starting_recovery_due,
};
use crate::s4b_schedule_model::ScheduleRefusal;
use central_engine_model::{
    Context, EngineTime, EventTag, Machine, MachineKind, StateTag, Transition, TransitionError,
    next_five_minute_mark, supported_time,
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
            ScheduleRunState::StartUnconfirmed { .. } => "start_unconfirmed",
        }
    }
    fn is_terminal(&self) -> bool {
        self.state.ended_at().is_some()
    }
}

/// Whether the run's Mac holds a live link to Central when a try is due.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacConnection {
    SessionClosed,
    Connected,
    Offline,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScheduleRunEvent {
    /// The driver takes up a newly recorded run.
    DispatchAttempt { mac: MacConnection },
    /// Revisit a committed, unconfirmed start without authorizing a new try.
    RecoverStart { mac: MacConnection },
    /// The Router reports the session accepted the turn for this try, at `accepted_at` on the
    /// Mac's clock; the run's start and timeout count from then (clamped into the run's mark
    /// and Central's now), not from when Central hears.
    TurnAccepted {
        attempt: StartAttempt,
        accepted_at: EngineTime,
    },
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
            Self::RecoverStart { .. } => "recover_start",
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
    pub due_at: EngineTime,
    pub attempt: StartAttempt,
    pub timeout: crate::RunTimeoutSeconds,
    pub recovery: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScheduleRunEffect {
    SendStartToMac(RunStart),
    ScheduleRetryAt(EngineTime),
    ScheduleTimeoutAt(EngineTime),
    ScheduleRecoveryAt(EngineTime),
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
                let too_late = match mac {
                    MacConnection::Offline => MissedReason::MacOffline,
                    MacConnection::SessionClosed => MissedReason::SessionClosed,
                    MacConnection::Connected => MissedReason::RetryWindowExpired,
                };
                try_start(run, StartAttempt::AT_MARK, mac, now, too_late)?
            }
            (ScheduleRunState::Starting { attempt }, ScheduleRunEvent::RecoverStart { mac }) => {
                let due = starting_recovery_due(run)
                    .ok_or_else(|| domain(ScheduleRefusal::out_of_range("dueAt")))?;
                let closes = run
                    .takeup_deadline()
                    .ok_or_else(|| domain(ScheduleRefusal::out_of_range("dueAt")))?;
                if now > closes {
                    (
                        ScheduleRunState::StartUnconfirmed { expired_at: now },
                        *attempt,
                        ScheduleRunEffect::ClearSchedule,
                    )
                } else {
                    if now < due {
                        return Err(TransitionError::Stale);
                    }
                    let effect = match mac {
                        MacConnection::Connected => {
                            ScheduleRunEffect::SendStartToMac(start(run, *attempt, true))
                        }
                        MacConnection::SessionClosed | MacConnection::Offline => {
                            let mut next = run.clone();
                            next.updated_at = now;
                            ScheduleRunEffect::ScheduleRecoveryAt(
                                starting_recovery_due(&next).ok_or_else(|| {
                                    domain(ScheduleRefusal::out_of_range("dueAt"))
                                })?,
                            )
                        }
                    };
                    (run.state.clone(), *attempt, effect)
                }
            }
            (
                ScheduleRunState::Starting { attempt },
                ScheduleRunEvent::TurnAccepted {
                    attempt: reported,
                    accepted_at,
                },
            ) => {
                if reported != *attempt {
                    return Err(TransitionError::Stale);
                }
                if !supported_time(accepted_at) {
                    return Err(domain(ScheduleRefusal::out_of_range("acceptedAt")));
                }
                // A turn is only started at or after the run's mark, so Central's now is too.
                if now < run.due_at {
                    return Err(TransitionError::Stale);
                }
                // The run starts when the Mac accepted the turn, however late the report reaches
                // Central. The Mac's clock is clamped into [due_at, now]: a clock behind Central's
                // reads no earlier than the run's mark, one ahead no later than Central's now, as
                // a message's send time is clamped; an accepted turn is never refused for skew.
                // The timeout counts from that start; a report so late that the timeout has
                // already passed schedules the timeout alarm at once.
                let started_at = accepted_at.clamp(run.due_at, now);
                let timeout_at = started_at
                    .checked_add_signed(run.effective_timeout.duration())
                    .ok_or_else(|| domain(ScheduleRefusal::out_of_range("timeoutAt")))?;
                (
                    ScheduleRunState::Running {
                        started_at,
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
                retry_or_miss(run, *attempt, reason, now)?
            }
            (
                ScheduleRunState::Retrying {
                    retries_used,
                    next_retry_at,
                    last_reason,
                },
                ScheduleRunEvent::RetryDue { mark, mac },
            ) => {
                if mark != *next_retry_at || now < *next_retry_at {
                    return Err(TransitionError::Stale);
                }
                let too_late = MissedReason::from(*last_reason);
                try_start(run, *retries_used, mac, now, too_late)?
            }
            (
                ScheduleRunState::Running {
                    started_at,
                    timeout_at,
                },
                ScheduleRunEvent::TurnFinished | ScheduleRunEvent::TurnFailed { .. },
            ) if now >= *timeout_at => (
                ScheduleRunState::TimedOut {
                    started_at: *started_at,
                    timed_out_at: now,
                },
                run.retry_count,
                ScheduleRunEffect::ClearSchedule,
            ),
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
                | ScheduleRunState::Missed { .. }
                | ScheduleRunState::StartUnconfirmed { .. },
                ScheduleRunEvent::DispatchAttempt { .. }
                | ScheduleRunEvent::RecoverStart { .. }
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
            ScheduleRunState::Starting { .. } => starting_recovery_due(run),
            ScheduleRunState::Finished { .. }
            | ScheduleRunState::TimedOut { .. }
            | ScheduleRunState::Failed { .. }
            | ScheduleRunState::Missed { .. }
            | ScheduleRunState::StartUnconfirmed { .. } => None,
        }
    }
}

type Moved = (ScheduleRunState, StartAttempt, ScheduleRunEffect);

fn domain(refusal: ScheduleRefusal) -> TransitionError<ScheduleRefusal> {
    TransitionError::Domain(refusal)
}

/// One try at `attempt`. Taken up after the run's take-up deadline, it is missed
/// for `too_late` whether or not the Mac is connected, and no start is sent: the Mac is not even
/// asked, so a late `RetryDue` records the previous try's reason. Within the deadline, which
/// covers the Engine's normal lateness after a mark, the try runs: sent when the Mac is
/// connected, or counted as a failed try when it is offline (so the third retry taken up at
/// 10:15:30 with the Mac offline is missed as `MacOffline`).
fn try_start(
    run: &ScheduleRunRecord,
    attempt: StartAttempt,
    mac: MacConnection,
    now: EngineTime,
    too_late: MissedReason,
) -> Result<Moved, TransitionError<ScheduleRefusal>> {
    let takeup_deadline = run
        .takeup_deadline()
        .ok_or_else(|| domain(ScheduleRefusal::out_of_range("dueAt")))?;
    if now > takeup_deadline {
        return Ok((
            ScheduleRunState::Missed {
                missed_at: now,
                reason: too_late,
            },
            attempt,
            ScheduleRunEffect::ClearSchedule,
        ));
    }
    match mac {
        MacConnection::SessionClosed => Ok((
            ScheduleRunState::Missed {
                missed_at: now,
                reason: MissedReason::SessionClosed,
            },
            attempt,
            ScheduleRunEffect::ClearSchedule,
        )),
        MacConnection::Connected => Ok((
            ScheduleRunState::Starting { attempt },
            attempt,
            ScheduleRunEffect::SendStartToMac(start(run, attempt, false)),
        )),
        MacConnection::Offline => retry_or_miss(run, attempt, StartFailureReason::MacOffline, now),
    }
}

fn start(run: &ScheduleRunRecord, attempt: StartAttempt, recovery: bool) -> RunStart {
    RunStart {
        run_id: run.run_id.clone(),
        schedule_id: run.schedule_id.clone(),
        target: run.target.clone(),
        instruction_text: run.instruction_text.clone(),
        due_at: run.due_at,
        attempt,
        timeout: run.effective_timeout,
        recovery,
    }
}

/// After the try at `attempt` failed at `now`: the next try at the next five-minute mark when
/// that mark is one of the three after the first try's (owner, 19 November: "Fifteen minutes in
/// all"), otherwise missed. The retry a mark stands for is its distance from the first try's
/// mark, so a failure at 10:06 for a 10:00 run retries at 10:10 as the second retry, and a
/// failure at 10:15 or later is missed. The 10:00 run recorded at 14:02, after downtime, retries
/// at 14:05, 14:10 and 14:15.
fn retry_or_miss(
    run: &ScheduleRunRecord,
    attempt: StartAttempt,
    reason: StartFailureReason,
    now: EngineTime,
) -> Result<Moved, TransitionError<ScheduleRefusal>> {
    let next_mark = next_five_minute_mark(now)
        .map_err(|_| domain(ScheduleRefusal::out_of_range("nextRetryAt")))?;
    let first_try_mark = run
        .first_try_mark()
        .ok_or_else(|| domain(ScheduleRefusal::out_of_range("createdAt")))?;
    let retry = match (attempt.next(), retry_at_mark(first_try_mark, next_mark)) {
        (Some(_), Some(retries_used)) if retries_used > attempt => Some(retries_used),
        (Some(_) | None, Some(_) | None) => None,
    };
    Ok(match retry {
        Some(retries_used) => (
            ScheduleRunState::Retrying {
                retries_used,
                next_retry_at: next_mark,
                last_reason: reason,
            },
            retries_used,
            ScheduleRunEffect::ScheduleRetryAt(next_mark),
        ),
        None => (
            ScheduleRunState::Missed {
                missed_at: now,
                reason: MissedReason::from(reason),
            },
            attempt,
            ScheduleRunEffect::ClearSchedule,
        ),
    })
}

macro_rules! edges {
    ($($from:literal $event:literal $to:literal $terminal:literal;)+) => {
        &[$(Transition { from: $from, event: $event, to: $to, terminal: $terminal }),+]
    };
}

const TRANSITIONS: &[Transition] = edges! {
    "due" "dispatch_attempt" "starting" false;
    "due" "dispatch_attempt" "retrying" false;
    "due" "dispatch_attempt" "missed" true;
    "starting" "recover_start" "starting" false;
    "starting" "recover_start" "start_unconfirmed" true;
    "starting" "turn_accepted" "running" false;
    "starting" "start_rejected" "retrying" false;
    "starting" "start_rejected" "missed" true;
    "retrying" "retry_due" "starting" false;
    "retrying" "retry_due" "retrying" false;
    "retrying" "retry_due" "missed" true;
    "running" "turn_finished" "finished" true;
    "running" "turn_finished" "timed_out" true;
    "running" "turn_failed" "failed" true;
    "running" "turn_failed" "timed_out" true;
    "running" "timeout_due" "timed_out" true;
};

#[cfg(test)]
#[path = "s4b_run_machine_test.rs"]
mod tests;

#[cfg(test)]
#[path = "s4b_run_machine_property_test.rs"]
mod property_tests;

#[cfg(test)]
#[path = "s4b_run_machine_window_test.rs"]
mod window_tests;
