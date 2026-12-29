#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! What this Mac knows of the scheduled runs it is running, until the disk or Central has it all.
//!
//! The disk and Central each take a run's outcomes in order and only whole: an end without its
//! start is refused by the one and ignored by the other. So a run's list is never shortened. It
//! is let go as one, when the run has ended and either of the two has every outcome.
use std::collections::{BTreeMap, HashSet};

use central_link_protocol::schedule_rpc::ScheduleRunOutcome;
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt};

/// One attempt of one scheduled run.
pub(crate) type ReportKey = (ScheduleRunId, StartAttempt);

/// One run's outcomes, and how many of them, counted from the first, are where they belong.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct KeptRun {
    pub(crate) context: Option<switchboard_machine_core_store::AcceptedTurnContext>,
    pub(crate) outcomes: Vec<ScheduleRunOutcome>,
    /// How many Central has answered for.
    pub(crate) told: usize,
    saved: usize,
    ended: bool,
}

impl KeptRun {
    /// Whether the outcomes so far are all on disk or all known to Central.
    fn is_safe(&self) -> bool {
        self.saved.max(self.told) >= self.outcomes.len()
    }
}

#[derive(Debug, Default)]
pub(crate) struct KeptOutcomes(BTreeMap<ReportKey, KeptRun>);

impl KeptOutcomes {
    pub(crate) fn target(
        &mut self,
        key: &ReportKey,
        context: switchboard_machine_core_store::AcceptedTurnContext,
    ) {
        let run = self.0.entry(key.clone()).or_default();
        if run.context.as_ref() != Some(&context) {
            run.context = Some(context);
            run.saved = 0;
        }
    }
    pub(crate) fn heard(&mut self, key: ReportKey, outcome: ScheduleRunOutcome) {
        let run = self.0.entry(key).or_default();
        run.ended |= !matches!(outcome, ScheduleRunOutcome::TurnAccepted { .. });
        if !run.outcomes.contains(&outcome) {
            run.outcomes.push(outcome);
        }
    }

    /// Nothing more will be heard of this run.
    pub(crate) fn run_ended(&mut self, key: &ReportKey) {
        self.change(key, |run| run.ended = true);
    }

    pub(crate) fn saved(&mut self, key: &ReportKey, count: usize) {
        self.change(key, |run| run.saved = run.saved.max(count));
    }

    pub(crate) fn told(&mut self, key: &ReportKey, count: usize) {
        self.change(key, |run| run.told = run.told.max(count));
    }

    /// Central asked for this run again, so what it was told did not reach it.
    pub(crate) fn tell_again(&mut self, key: &ReportKey) {
        self.change(key, |run| run.told = 0);
    }

    fn change(&mut self, key: &ReportKey, change: impl FnOnce(&mut KeptRun)) {
        if let Some(run) = self.0.get_mut(key) {
            change(run);
            if run.ended && run.is_safe() {
                self.0.remove(key);
            }
        }
    }

    /// The run, when Central has not heard all of it.
    pub(crate) fn untold(&self, key: &ReportKey) -> Option<&KeptRun> {
        self.0.get(key).filter(|run| run.told < run.outcomes.len())
    }

    /// Up to `limit` runs Central has not heard all of, from the one after `cursor` round to it.
    pub(crate) fn untold_after(
        &self,
        cursor: Option<&ReportKey>,
        busy: &HashSet<ReportKey>,
        limit: usize,
    ) -> Vec<ReportKey> {
        let after = |key: &&ReportKey| cursor.is_none_or(|cursor| *key > cursor);
        let keys = || {
            self.0
                .keys()
                .filter(|key| self.untold(key).is_some() && !busy.contains(*key))
        };
        keys()
            .filter(after)
            .chain(keys().filter(|key| !after(key)))
            .take(limit)
            .cloned()
            .collect()
    }

    pub(crate) fn has_untold(&self) -> bool {
        self.0.keys().any(|key| self.untold(key).is_some())
    }

    pub(crate) fn unsaved(&self) -> Vec<(ReportKey, KeptRun)> {
        self.select(|run| run.saved < run.outcomes.len())
    }

    /// The runs that would be lost if the Router were gone now.
    pub(crate) fn unsafe_runs(&self) -> Vec<(ReportKey, KeptRun)> {
        self.select(|run| !run.is_safe())
    }

    fn select(&self, wanted: impl Fn(&KeptRun) -> bool) -> Vec<(ReportKey, KeptRun)> {
        self.0
            .iter()
            .filter(|(_, run)| wanted(run))
            .map(|(key, run)| (key.clone(), run.clone()))
            .collect()
    }

    pub(crate) fn contains(&self, key: &ReportKey) -> bool {
        self.0.contains_key(key)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}
