//! The schedule job's owned rules, rows and plans.
#![forbid(unsafe_code)]

mod automation_timer;
mod due_queries;
mod finish;
mod request_plan;
mod s4b_run_machine;
mod s4b_run_model;
mod s4b_schedule_machine;
mod s4b_schedule_model;
mod s4b_schedule_rules;
#[cfg(test)]
mod s4b_test_fixtures;
mod stored_rows;
mod timed_store;
mod timing;

pub use automation_timer::{AutomationTimer, Effect, Event, State};
pub use due_queries::due_schedules;
pub use finish::{AutomationFinish, automation_finish_store};
pub use request_plan::{disable_automation_read, plan_disable_automation, plan_set_automation};
pub use s4b_run_machine::{
    MacConnection, RunStart, ScheduleRunEffect, ScheduleRunEvent, ScheduleRunMachine,
};
pub use s4b_run_model::{
    MissedReason, RunFailureSummary, ScheduleRunId, ScheduleRunRecord, ScheduleRunState,
    StartAttempt, StartFailureReason,
};
pub use s4b_schedule_machine::{PreviousRun, ScheduleEffect, ScheduleEvent, ScheduleMachine};
pub use s4b_schedule_model::{
    GRID_SECONDS, RunTimeoutSeconds, ScheduleActor, ScheduleCreator, ScheduleDefinition,
    ScheduleEnd, ScheduleLifecycleState, ScheduleRecord, ScheduleRefusal, ThreadOwnership,
};
pub use s4b_schedule_rules::{
    admit_schedule, admit_timing, can_mutate_schedule, check_thread_ownership,
    is_run_retention_eligible, is_schedule_retention_eligible,
};
pub use stored_rows::AutomationRow;
pub use timed_store::AutomationStore;
pub use timing::set_automation_refusal;
