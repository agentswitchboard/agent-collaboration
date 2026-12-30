//! The schedule job's owned rules, rows and plans.
#![forbid(unsafe_code)]

mod automation_timer;
mod due_queries;
mod finish;
mod request_plan;
mod s4b_due_entries;
#[path = "schedules/s4b_fresh_launch.rs"]
mod s4b_fresh_launch;
#[path = "schedules/s4b_instructions.rs"]
mod s4b_instructions;
#[path = "schedules/s4b_portable_jsonl.rs"]
mod s4b_portable_jsonl;
mod s4b_run_machine;
mod s4b_run_model;
mod s4b_run_reports;
mod s4b_schedule_errors;
mod s4b_schedule_execution;
mod s4b_schedule_machine;
mod s4b_schedule_model;
mod s4b_schedule_reads;
#[path = "schedules/s4b_schedule_reconnect.rs"]
mod s4b_schedule_reconnect;
mod s4b_schedule_repository;
mod s4b_schedule_rules;
mod s4b_schedule_service;
pub use s4b_fresh_launch::FreshLaunchFacts;
mod s4b_schedule_store_rows;
mod s4b_schedule_views;
#[path = "schedules/s4b_schedule_writes.rs"]
mod s4b_schedule_writes;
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

pub use s4b_due_entries::{s4b_run_due_key, s4b_schedule_due_key};
pub use s4b_run_reports::{RunOutcome, RunReportResult};
pub use s4b_schedule_execution::{ScheduleDueResult, StartDispatchFailure};
pub use s4b_schedule_service::{
    AdmittedScheduleRecipient, ScheduleRecipientAdmission, ScheduleService,
};
pub use s4b_schedule_store_rows::DispatchedRunAttachment;
