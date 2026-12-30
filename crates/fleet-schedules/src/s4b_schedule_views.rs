#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Projects the validated owner records into the public schedule and run views.

use central_storage::StoreFailure;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_model::s4b_schedule_wire as wire;

use crate::{
    MissedReason, ScheduleCreator, ScheduleEnd, ScheduleLifecycleState, ScheduleRecord,
    ScheduleRunRecord, ScheduleRunState, ThreadOwnership,
};

pub(crate) fn creator_from_view(creator: &wire::ScheduleCreatorView) -> ScheduleCreator {
    match creator {
        wire::ScheduleCreatorView::Session { session } => ScheduleCreator::Session {
            session: session.clone(),
        },
        wire::ScheduleCreatorView::Person { person_id } => ScheduleCreator::Person {
            person_id: person_id.clone(),
        },
    }
}

pub(crate) const fn lifecycle(state: ScheduleLifecycleState) -> wire::ScheduleLifecycleState {
    match state {
        ScheduleLifecycleState::Active => wire::ScheduleLifecycleState::Active,
        ScheduleLifecycleState::Disabled => wire::ScheduleLifecycleState::Disabled,
        ScheduleLifecycleState::Finished => wire::ScheduleLifecycleState::Finished,
    }
}

pub(crate) fn schedule_summary(
    schedule: &ScheduleRecord,
) -> Result<wire::ScheduleSummaryView, StoreFailure> {
    wire::ScheduleSummaryView::try_from(wire::ScheduleSummaryParts {
        schedule_id: schedule.schedule_id.clone(),
        target: schedule.target.clone(),
        thread_ownership: match schedule.ownership {
            ThreadOwnership::OwnThread => wire::ThreadOwnership::OwnThread,
            ThreadOwnership::ExistingSession => wire::ThreadOwnership::ExistingSession,
        },
        timing: schedule.timing.clone(),
        run_timeout_seconds: schedule
            .run_timeout
            .seconds()
            .try_into()
            .map_err(|_| corrupt("run_timeout_seconds"))?,
        state: lifecycle(schedule.state),
        creator: match &schedule.creator {
            ScheduleCreator::Session { session } => wire::ScheduleCreatorView::Session {
                session: session.clone(),
            },
            ScheduleCreator::Person { person_id } => wire::ScheduleCreatorView::Person {
                person_id: person_id.clone(),
            },
        },
        created_at: schedule.created_at,
        anchor_at: schedule.anchor_at,
        next_due_at: schedule.next_due_at,
        ends_at: match schedule.ends_at {
            ScheduleEnd::None {} => wire::ScheduleEnd::None {},
            ScheduleEnd::At { at } => wire::ScheduleEnd::At { at },
        },
        updated_at: schedule.updated_at,
    })
    .map_err(|_| corrupt("automation_schedules"))
}

fn missed_reason(reason: MissedReason) -> wire::MissedReason {
    match reason {
        MissedReason::CentralBusy => wire::MissedReason::CentralBusy,
        MissedReason::MacOffline => wire::MissedReason::MacOffline,
        MissedReason::SessionBusy => wire::MissedReason::SessionBusy,
        MissedReason::InternalFault => wire::MissedReason::InternalFault,
        MissedReason::SessionBlocked => wire::MissedReason::SessionBlocked,
        MissedReason::SessionClosed => wire::MissedReason::SessionClosed,
        MissedReason::SessionGone => wire::MissedReason::SessionGone,
        MissedReason::PreviousRunStillRunning => wire::MissedReason::PreviousRunStillRunning,
        MissedReason::RetryWindowExpired => wire::MissedReason::RetryWindowExpired,
    }
}

pub(crate) fn run_summary(
    run: &ScheduleRunRecord,
) -> Result<wire::ScheduleRunSummaryView, StoreFailure> {
    use wire::ScheduleRunStateKind as Kind;
    let mut summary = wire::ScheduleRunSummaryParts {
        run_session_id: run.run_session_id.clone(),
        run_summary: run.run_summary.clone(),
        run_id: run
            .run_id
            .as_str()
            .to_owned()
            .try_into()
            .map_err(|_| corrupt("run_id"))?,
        schedule_id: run.schedule_id.clone(),
        machine_id: run.target.machine_id.clone(),
        session_id: run.target.session_id.clone(),
        state: Kind::Due,
        retry_count: run
            .retry_count
            .get()
            .try_into()
            .map_err(|_| corrupt("retry_count"))?,
        due_at: run.due_at,
        started_at: None,
        finished_at: run.state.ended_at(),
        missed_reason: None,
        failure_summary: None,
        updated_at: run.updated_at,
    };
    summary.state = match &run.state {
        ScheduleRunState::Due {} => Kind::Due,
        ScheduleRunState::Starting { .. } => Kind::Starting,
        ScheduleRunState::Retrying { .. } => Kind::Retrying,
        ScheduleRunState::Running { started_at, .. } => {
            summary.started_at = Some(*started_at);
            Kind::Running
        }
        ScheduleRunState::Finished { started_at, .. } => {
            summary.started_at = Some(*started_at);
            Kind::Finished
        }
        ScheduleRunState::TimedOut { started_at, .. } => {
            summary.started_at = Some(*started_at);
            Kind::TimedOut
        }
        ScheduleRunState::Failed {
            started_at, reason, ..
        } => {
            summary.started_at = Some(*started_at);
            summary.failure_summary = Some(
                reason
                    .as_str()
                    .to_owned()
                    .try_into()
                    .map_err(|_| corrupt("failure_summary"))?,
            );
            Kind::Failed
        }
        ScheduleRunState::StartUnconfirmed { .. } => Kind::StartUnconfirmed,
        ScheduleRunState::Missed { reason, .. } => {
            summary.missed_reason = Some(missed_reason(*reason));
            Kind::Missed
        }
    };
    summary
        .try_into()
        .map_err(|_| corrupt("automation_schedule_runs"))
}

pub(crate) fn run_state_tag(state: wire::ScheduleRunStateKind) -> String {
    use wire::ScheduleRunStateKind as Kind;
    match state {
        Kind::Due => "due",
        Kind::Starting => "starting",
        Kind::Retrying => "retrying",
        Kind::Running => "running",
        Kind::Finished => "finished",
        Kind::TimedOut => "timed_out",
        Kind::Failed => "failed",
        Kind::Missed => "missed",
        Kind::StartUnconfirmed => "start_unconfirmed",
    }
    .to_owned()
}
