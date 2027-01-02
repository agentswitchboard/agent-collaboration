#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The Host's execution boundary for an admitted schedule start.

use std::{future::Future, pin::Pin};
use switchboard_coordination_ports::schedule_tools::{ScheduleRunOutcome, StartScheduleRun};

pub use crate::schedule_attempt_book::{ScheduleAttemptStorePort, StartAdmission};

pub type ScheduleRunFuture<'run> = Pin<Box<dyn Future<Output = ()> + Send + 'run>>;

pub trait ScheduleRunReporter: Send + Sync {
    fn observe_child(&self, _session: &str) {}
    fn captures_summary(&self) -> bool {
        false
    }
    /// Marks the point of no return immediately before submitting the prompt to the provider.
    /// Graceful shutdown only records `StartFailed(MacOffline)` for claims where neither this nor
    /// any outcome report was reached.
    fn mark_submission_started(&self) {}

    /// Called before acceptance and again when an ACP turn acquires its native id.
    fn observe_target(&self, _endpoint: String, _turn: Option<String>) {}

    /// Retains the outcome in order and hands it to the link's delivery task.
    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_>;
}

pub use switchboard_machine_core_store::AcceptedAttemptRow as AcceptedAttemptRecovery;
pub trait ScheduleRunExecutionPort: Send + Sync {
    fn recover_accepted_run<'a>(
        &'a self,
        _attempt: AcceptedAttemptRecovery,
        _reporter: &'a dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'a> {
        Box::pin(std::future::ready(()))
    }
    fn execute<'run>(
        &'run self,
        start: StartScheduleRun,
        reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run>;
}
