#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The closed schedule answers. Each reports what Central recorded; a run's own state says
//! whether its session accepted the turn. Lists and write answers carry summaries only: the
//! instruction text is returned by `show` and `runShow` alone. An answer is accepted only for
//! the request it answers: a change only in a state that change can leave, a page only when it
//! is the page asked for, and every listed item inside the filters that request named.
use super::{
    OperationId, ScheduleLifecycleState, ScheduleListPage, ScheduleOperationError,
    ScheduleOperationKind, SchedulePageLimit, ScheduleRequestSubject, ScheduleRunId,
    ScheduleRunSummaryView, ScheduleSummaryView,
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
    /// One page of schedules, without their instructions, echoing the page it answers: at most
    /// `limit` schedules after `afterScheduleId`.
    Listed {
        limit: SchedulePageLimit,
        after_schedule_id: Option<AutomationId>,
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
    /// One page of the run log, without the instructions the runs froze, echoing the page it
    /// answers: at most `limit` runs after `afterRunId`.
    RunsListed {
        limit: SchedulePageLimit,
        after_run_id: Option<ScheduleRunId>,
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
    /// the request's operation id, every schedule or run the request named, a lifecycle state
    /// the change can leave, a page that echoes the page asked for, holds no more than its
    /// limit and continues forward, and every listed item inside the request's filters.
    #[must_use]
    pub fn answers(&self, subject: &ScheduleRequestSubject) -> bool {
        use ScheduleLifecycleState as State;
        let operation = |id: &OperationId| subject.operation_id.as_ref() == Some(id);
        let schedule = |id: &AutomationId| subject.schedule_id.as_ref() == Some(id);
        let kind = |expected: ScheduleOperationKind| subject.kind == expected;
        let changed = |expected, operation_id: &OperationId, view: &ScheduleSummaryView| {
            kind(expected) && operation(operation_id) && schedule(view.schedule_id())
        };
        let within = |limit: &SchedulePageLimit, count: usize| count <= usize::from(limit.get());
        match self {
            // A new schedule is active; a disable leaves it disabled; an enable leaves it active,
            // or finished when it was enabled past its last occurrence.
            Self::Created {
                operation_id,
                schedule: created,
            } => {
                kind(ScheduleOperationKind::Create)
                    && operation(operation_id)
                    && created.state() == State::Active
            }
            Self::Listed {
                limit,
                after_schedule_id,
                schedules,
                next_after_schedule_id,
            } => {
                let Some(ScheduleListPage::Schedules {
                    limit: asked_limit,
                    after_schedule_id: asked_after,
                }) = &subject.page
                else {
                    return false;
                };
                kind(ScheduleOperationKind::List)
                    && asked_after == after_schedule_id
                    && asked_limit == limit
                    && within(limit, schedules.len())
                    && schedules
                        .iter()
                        .all(|listed| after_schedule_id.as_ref() != Some(listed.schedule_id()))
                    && continues_forward(
                        after_schedule_id.as_ref(),
                        schedules.iter().map(ScheduleSummaryView::schedule_id),
                        next_after_schedule_id.as_ref(),
                    )
                    && subject
                        .list_filter
                        .as_ref()
                        .is_some_and(|filter| schedules.iter().all(|listed| filter.admits(listed)))
            }
            Self::Shown {
                schedule: shown, ..
            } => kind(ScheduleOperationKind::Show) && schedule(shown.schedule_id()),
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
            } => {
                changed(ScheduleOperationKind::Disable, operation_id, schedule)
                    && schedule.state() == State::Disabled
            }
            Self::Enabled {
                operation_id,
                schedule,
            } => {
                changed(ScheduleOperationKind::Enable, operation_id, schedule)
                    && match schedule.state() {
                        State::Active | State::Finished => true,
                        State::Disabled => false,
                    }
            }
            Self::RunsListed {
                limit,
                after_run_id,
                runs,
                next_after_run_id,
            } => {
                let Some(ScheduleListPage::Runs {
                    limit: asked_limit,
                    after_run_id: asked_after,
                }) = &subject.page
                else {
                    return false;
                };
                kind(ScheduleOperationKind::RunsList)
                    && asked_after == after_run_id
                    && asked_limit == limit
                    && within(limit, runs.len())
                    && continues_forward(
                        after_run_id.as_ref(),
                        runs.iter().map(ScheduleRunSummaryView::run_id),
                        next_after_run_id.as_ref(),
                    )
                    && subject.run_filter.as_ref().is_some_and(|filter| {
                        runs.iter().all(|run| {
                            filter.admits(run)
                                && after_run_id.as_ref() != Some(run.run_id())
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

/// Whether a page's continuation moves forward: it is never the cursor the page continued
/// from (the same page again, empty or not), and never an item before the page's last (part
/// of this page again). An empty page may still name a later cursor; the last item may be it.
fn continues_forward<'page, Cursor: PartialEq + 'page>(
    after: Option<&Cursor>,
    items: impl ExactSizeIterator<Item = &'page Cursor>,
    next: Option<&Cursor>,
) -> bool {
    let Some(next) = next else {
        return true;
    };
    let before_last = items.len().saturating_sub(1);
    after != Some(next) && items.take(before_last).all(|listed| listed != next)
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
