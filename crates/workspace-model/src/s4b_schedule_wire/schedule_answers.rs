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
    InstructionCreated {
        operation_id: OperationId,
        instruction: super::InstructionView,
    },
    InstructionRevised {
        operation_id: OperationId,
        instruction: super::InstructionView,
    },
    InstructionShown {
        instruction: super::InstructionView,
    },
    InstructionsListed {
        instructions: Vec<super::InstructionView>,
        next_after_instruction_id: Option<super::InstructionId>,
    },
    RevisionsListed {
        revisions: Vec<super::InstructionView>,
        next_after_revision: Option<u32>,
    },
    Exported {
        schedule_id: AutomationId,
        jsonl: String,
    },
    Imported {
        operation_id: OperationId,
        schedule_ids: Vec<AutomationId>,
    },
    /// The schedule is stored and will fire at its next due mark.
    Created {
        operation_id: OperationId,
        schedule: Box<ScheduleSummaryView>,
    },
    /// One page of schedules, without their instructions, echoing the page it answers: at most
    /// `limit` schedules after `afterScheduleId`, in ascending schedule id order (UUIDv7 keyset
    /// order), each above `afterScheduleId`. `nextAfterScheduleId` is at or above the last
    /// schedule listed, and above `afterScheduleId` on an empty page, so following it never
    /// revisits a page.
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
    TimingUpdated {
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
    /// answers: at most `limit` runs after `afterRunId`, newest first: in descending run id
    /// order (UUIDv7 keyset order), each older than `afterRunId`. `nextAfterRunId` is the
    /// last run listed or older, and older than `afterRunId` on an empty page, so following it
    /// pages back through older runs and never revisits a page.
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
            Self::InstructionCreated {
                operation_id,
                instruction,
            } => {
                kind(ScheduleOperationKind::CreateInstruction)
                    && operation(operation_id)
                    && instruction.revision == 1
            }
            Self::InstructionRevised {
                operation_id,
                instruction,
            } => {
                kind(ScheduleOperationKind::UpdateInstructionTemplate)
                    && operation(operation_id)
                    && instruction.revision > 1
            }
            Self::InstructionShown { instruction } => {
                kind(ScheduleOperationKind::ShowInstruction) && instruction.revision > 0
            }
            Self::InstructionsListed { .. } => kind(ScheduleOperationKind::ListInstructions),
            Self::RevisionsListed { .. } => kind(ScheduleOperationKind::ListInstructionRevisions),
            Self::Exported { schedule_id, .. } => {
                kind(ScheduleOperationKind::Export) && schedule(schedule_id)
            }
            Self::Imported {
                operation_id,
                schedule_ids,
            } => {
                kind(ScheduleOperationKind::Import)
                    && operation(operation_id)
                    && !schedule_ids.is_empty()
            }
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
                    && continues_forward(
                        PageOrder::Ascending,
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
            Self::TimingUpdated {
                operation_id,
                schedule,
            } => changed(ScheduleOperationKind::UpdateTiming, operation_id, schedule),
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
                        PageOrder::Descending,
                        after_run_id.as_ref(),
                        runs.iter().map(ScheduleRunSummaryView::run_id),
                        next_after_run_id.as_ref(),
                    )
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

/// The keyset order a page walks in (UUIDv7 ids sort by when they were made).
#[derive(Clone, Copy)]
enum PageOrder {
    /// Oldest first: schedules.
    Ascending,
    /// Newest first: the run log, whose continuation pages back into older runs.
    Descending,
}

impl PageOrder {
    /// Whether `later` comes strictly after `earlier` on a page walked in this order.
    fn strictly_after<Cursor: Ord>(self, earlier: &Cursor, later: &Cursor) -> bool {
        match self {
            Self::Ascending => later > earlier,
            Self::Descending => later < earlier,
        }
    }
}

/// Whether a page keeps its keyset order: every item strictly after the one before it, the
/// first after the cursor the page continued from; and the continuation the last item or after
/// it, or, on an empty page, strictly after that cursor. Each page then starts strictly after
/// the last, so following continuations can never return to a page, repeat an item or loop
/// through any number of pages.
fn continues_forward<'page, Cursor: Ord + 'page>(
    order: PageOrder,
    after: Option<&'page Cursor>,
    items: impl IntoIterator<Item = &'page Cursor>,
    next: Option<&'page Cursor>,
) -> bool {
    let mut last_listed = None;
    for item in items {
        if last_listed
            .or(after)
            .is_some_and(|before| !order.strictly_after(before, item))
        {
            return false;
        }
        last_listed = Some(item);
    }
    match (next, last_listed, after) {
        (None, _, _) => true,
        (Some(next), Some(last), _) => next == last || order.strictly_after(last, next),
        (Some(next), None, Some(after)) => order.strictly_after(after, next),
        (Some(_), None, None) => true,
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
