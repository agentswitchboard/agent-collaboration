#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The Host's execution boundary for an admitted schedule start.

use std::{future::Future, pin::Pin};
use switchboard_coordination_ports::schedule_tools::{ScheduleRunOutcome, StartScheduleRun};

pub use crate::schedule_attempt_book::{ScheduleAttemptStorePort, StartAdmission};

pub type ScheduleRunFuture<'run> = Pin<Box<dyn Future<Output = ()> + Send + 'run>>;

pub trait ScheduleRunReporter: Send + Sync {
    /// Retains the outcome in order and hands it to the link's delivery task.
    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_>;
}

pub trait ScheduleRunExecutionPort: Send + Sync {
    fn execute<'run>(
        &'run self,
        start: StartScheduleRun,
        reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run>;
}
