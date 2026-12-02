#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The closed schedule answers. Each reports what Central recorded; a run's own state says
//! whether its session accepted the turn. Lists and write answers carry summaries only: the
//! instruction text is returned by `show` and `runShow` alone. An answer is accepted only for
//! the request it answers, every listed item inside the filters that request named.
use super::{
    OperationId, ScheduleOperationError, ScheduleOperationKind, ScheduleRequestSubject,
    ScheduleRunId, ScheduleRunSummaryView, ScheduleSummaryView,
};
use crate::PostText;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::AutomationId;

/// Every answer a schedule operation can return.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleAnswer {
    /// The schedule is stored and will fire at its next due mark.
    Created {
        operation_id: OperationId,
        schedule: Box<ScheduleSummaryView>,
    },
    /// One page of schedules, without their instructions.
    Listed {
        schedules: Vec<ScheduleSummaryView>,
        next_after_schedule_id: Option<AutomationId>,
    },
    /// One schedule and its instruction.
    Shown {
        schedule: Box<ScheduleSummaryView>,
        instruction: PostText,
    },
    InstructionUpdated {
        operation_id: OperationId,
        schedule: Box<ScheduleSummaryView>,
    },
    TimeoutUpdated {
        operation_id: OperationId,
        schedule: Box<ScheduleSummaryView>,
    },
    Disabled {
        operation_id: OperationId,
        schedule: Box<ScheduleSummaryView>,
    },
    Enabled {
        operation_id: OperationId,
        schedule: Box<ScheduleSummaryView>,
    },
    /// One page of the run log, without the instructions the runs froze.
    RunsListed {
        runs: Vec<ScheduleRunSummaryView>,
        next_after_run_id: Option<ScheduleRunId>,
    },
    /// One run and the instruction it froze when it was recorded.
    RunShown {
        run: Box<ScheduleRunSummaryView>,
        frozen_instruction: PostText,
    },
}

impl ScheduleAnswer {
    /// Whether this answer can answer the request the subject names: the same operation kind,
    /// the request's operation id, every schedule or run the request named, and every listed
    /// item inside the request's filters.
    #[must_use]
    pub fn answers(&self, subject: &ScheduleRequestSubject) -> bool {
        let operation = |id: &OperationId| subject.operation_id.as_ref() == Some(id);
        let schedule = |id: &AutomationId| subject.schedule_id.as_ref() == Some(id);
        let kind = |expected: ScheduleOperationKind| subject.kind == expected;
        let changed = |expected, operation_id: &OperationId, view: &ScheduleSummaryView| {
            kind(expected) && operation(operation_id) && schedule(&view.schedule_id)
        };
        match self {
            Self::Created {
                operation_id,
                schedule: _,
            } => kind(ScheduleOperationKind::Create) && operation(operation_id),
            Self::Listed { schedules, .. } => {
                kind(ScheduleOperationKind::List)
                    && subject
                        .list_filter
                        .as_ref()
                        .is_some_and(|filter| schedules.iter().all(|listed| filter.admits(listed)))
            }
            Self::Shown {
                schedule: shown, ..
            } => kind(ScheduleOperationKind::Show) && schedule(&shown.schedule_id),
            Self::InstructionUpdated {
                operation_id,
                schedule,
            } => changed(
                ScheduleOperationKind::UpdateInstruction,
                operation_id,
                schedule,
            ),
            Self::TimeoutUpdated {
                operation_id,
                schedule,
            } => changed(ScheduleOperationKind::UpdateTimeout, operation_id, schedule),
            Self::Disabled {
                operation_id,
                schedule,
            } => changed(ScheduleOperationKind::Disable, operation_id, schedule),
            Self::Enabled {
                operation_id,
                schedule,
            } => changed(ScheduleOperationKind::Enable, operation_id, schedule),
            Self::RunsListed { runs, .. } => {
                kind(ScheduleOperationKind::RunsList)
                    && subject.run_filter.as_ref().is_some_and(|filter| {
                        runs.iter().all(|run| {
                            filter.admits(run)
                                && subject
                                    .schedule_id
                                    .as_ref()
                                    .is_none_or(|named| run.schedule_id() == named)
                        })
                    })
            }
            Self::RunShown { run, .. } => {
                kind(ScheduleOperationKind::RunShow)
                    && subject.run_id.as_ref() == Some(run.run_id())
            }
        }
    }
}

/// A schedule operation's outcome: its closed answer or its actionable error.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleResult {
    Answered(ScheduleAnswer),
    Failed(ScheduleOperationError),
}

/// Central's reply to one schedule command, echoing the request's subject.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleCommandReply {
    pub subject: ScheduleRequestSubject,
    pub result: ScheduleResult,
}
