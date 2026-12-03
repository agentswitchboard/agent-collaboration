#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Bounded replay memory for starts that may already have reached the harness.

use std::{collections::BTreeMap, time::Duration};

use router_clock::ClockInstant;
use switchboard_coordination_ports::schedule_tools::{
    ScheduleRunId, ScheduleRunOutcome, StartAttempt, StartScheduleRun,
};

pub(crate) const MAX_RUNNING_ATTEMPTS: usize = 8;
const MAX_REMEMBERED_RUNS: usize = 128;
// Central's take-up window is 15m50s. Retain proof beyond it and its last reply budget.
const REPLAY_WINDOW: Duration = Duration::from_secs(17 * 60);

#[derive(Default)]
pub(crate) struct AttemptBook(BTreeMap<ScheduleRunId, RunAttempt>);

struct RunAttempt {
    attempt: StartAttempt,
    running: bool,
    retained_until: ClockInstant,
    outcomes: Vec<ScheduleRunOutcome>,
}

pub(crate) enum StartAdmission {
    Execute,
    Replay(Vec<ScheduleRunOutcome>),
    Full,
}

impl AttemptBook {
    pub(crate) fn admit(&mut self, start: &StartScheduleRun, now: ClockInstant) -> StartAdmission {
        self.0
            .retain(|_, entry| entry.running || entry.retained_until > now);
        if let Some(entry) = self.0.get(&start.run_id) {
            let rejected = matches!(
                entry.outcomes.as_slice(),
                [ScheduleRunOutcome::StartFailed { .. }]
            );
            if start.attempt == entry.attempt {
                return StartAdmission::Replay(entry.outcomes.clone());
            }
            // A later attempt can execute only after this Mac proved the prior one unsent.
            if start.attempt < entry.attempt || entry.running || !rejected {
                return StartAdmission::Replay(Vec::new());
            }
        }
        if (!self.0.contains_key(&start.run_id) && self.0.len() >= MAX_REMEMBERED_RUNS)
            || self.0.values().filter(|entry| entry.running).count() >= MAX_RUNNING_ATTEMPTS
        {
            return StartAdmission::Full;
        }
        StartAdmission::Execute
    }

    pub(crate) fn begin(&mut self, start: &StartScheduleRun, now: ClockInstant) {
        self.0.insert(
            start.run_id.clone(),
            RunAttempt {
                attempt: start.attempt,
                running: true,
                retained_until: now.after(REPLAY_WINDOW),
                outcomes: Vec::new(),
            },
        );
    }

    pub(crate) fn remember(
        &mut self,
        run: &ScheduleRunId,
        outcome: &ScheduleRunOutcome,
        now: ClockInstant,
    ) -> bool {
        let Some(entry) = self.0.get_mut(run) else {
            return false;
        };
        let allowed = matches!(
            (entry.outcomes.as_slice(), outcome),
            (
                [],
                ScheduleRunOutcome::TurnAccepted { .. } | ScheduleRunOutcome::StartFailed { .. }
            ) | (
                [ScheduleRunOutcome::TurnAccepted { .. }],
                ScheduleRunOutcome::TurnFinished {} | ScheduleRunOutcome::TurnFailed { .. }
            )
        );
        if allowed {
            entry.retained_until = now.after(REPLAY_WINDOW);
            entry.outcomes.push(outcome.clone());
        }
        allowed
    }

    pub(crate) fn finished(&mut self, run: &ScheduleRunId, now: ClockInstant) {
        if let Some(entry) = self.0.get_mut(run) {
            entry.running = false;
            entry.retained_until = now.after(REPLAY_WINDOW);
        }
    }
}
