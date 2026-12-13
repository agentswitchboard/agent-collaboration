#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Decide which predecessor spans the next mark and which can settle now.

use crate::{
    MacConnection, ScheduleRunEvent, ScheduleRunState, s4b_run_model::retry_takeup_deadline,
};
use central_engine_model::EngineTime;

/// Whether a predecessor run was still active at `occurrence`, regardless of whether
/// Central already settled its timeout or completion before processing `occurrence`.
pub(super) fn predecessor_spanned_mark(
    run: &crate::ScheduleRunRecord,
    occurrence: EngineTime,
) -> bool {
    let window_open =
        || retry_takeup_deadline(run.due_at).is_none_or(|closes| occurrence <= closes);
    match run.state {
        ScheduleRunState::Running { timeout_at, .. } => timeout_at > occurrence,
        ScheduleRunState::TimedOut { started_at, .. } => started_at
            .checked_add_signed(run.effective_timeout.duration())
            .is_none_or(|timeout_at| timeout_at > occurrence),
        ScheduleRunState::Finished { finished_at, .. }
        | ScheduleRunState::Failed { finished_at, .. } => finished_at > occurrence,
        ScheduleRunState::Due {}
        | ScheduleRunState::Starting { .. }
        | ScheduleRunState::Retrying { .. }
        | ScheduleRunState::StartUnconfirmed { .. } => window_open(),
        ScheduleRunState::Missed { .. } => false,
    }
}

pub(super) fn expired_predecessor_event(
    run: &crate::ScheduleRunRecord,
    now: EngineTime,
) -> Option<ScheduleRunEvent> {
    let past_takeup = || retry_takeup_deadline(run.due_at).is_some_and(|closes| now > closes);
    match run.state {
        ScheduleRunState::Running { timeout_at, .. } if timeout_at <= now => {
            Some(ScheduleRunEvent::TimeoutDue { at: timeout_at })
        }
        ScheduleRunState::Starting { .. } if past_takeup() => {
            Some(ScheduleRunEvent::RecoverStart {
                mac: MacConnection::Offline,
            })
        }
        ScheduleRunState::Retrying { next_retry_at, .. } if past_takeup() => {
            Some(ScheduleRunEvent::RetryDue {
                mark: next_retry_at,
                mac: MacConnection::Offline,
            })
        }
        ScheduleRunState::Due {}
        | ScheduleRunState::Running { .. }
        | ScheduleRunState::Starting { .. }
        | ScheduleRunState::Retrying { .. }
        | ScheduleRunState::Finished { .. }
        | ScheduleRunState::TimedOut { .. }
        | ScheduleRunState::Failed { .. }
        | ScheduleRunState::Missed { .. }
        | ScheduleRunState::StartUnconfirmed { .. } => None,
    }
}
