use super::{
    Arc, AtomicBool, AttemptDriver, Duration, OutboundDelivery, ReportKey, ScheduleRunId,
    ScheduleRunOutcome, StartAdmission, StartAttempt, StartScheduleRun, observe_attempt, watch,
};
use crate::schedule_run_port::{AcceptedAttemptRecovery, ScheduleRunFuture, ScheduleRunReporter};
struct RecoveryReporter {
    key: ReportKey,
    heard: tokio::sync::mpsc::UnboundedSender<super::HeardOutcome>,
}
impl ScheduleRunReporter for RecoveryReporter {
    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
        let _ = self.heard.send((self.key.clone(), outcome));
        Box::pin(std::future::ready(()))
    }
}
impl AttemptDriver {
    pub(super) fn keep_observation(&mut self, key: ReportKey, outcome: ScheduleRunOutcome) {
        if let Some(owed) = &self.owed {
            owed.clear_owed(&key);
        }
        if let Some(target) = self.targets.get_mut(&key)
            && target.has_changed().unwrap_or(true)
            && let Some(context) = target.borrow_and_update().clone()
        {
            if !self.save_tasks.is_empty() && self.kept.contains(&key) {
                self.revised.insert(key.clone());
            }
            self.kept.target(&key, context);
        }
        self.kept.heard(key, outcome);
    }
    pub(super) fn recover(&mut self, rows: Vec<AcceptedAttemptRecovery>) {
        for row in rows {
            let key = (row.run_id.clone(), row.attempt);
            if self.targets.contains_key(&key) || self.kept.contains(&key) {
                continue;
            }
            self.kept.heard(
                key.clone(),
                ScheduleRunOutcome::TurnAccepted {
                    run_session_id: row.run_session_id.clone(),
                    accepted_at: row.accepted_at,
                },
            );
            self.kept.saved(&key, 1);
            if row.acknowledged {
                self.kept.told(&key, 1);
            }
            let reporter = RecoveryReporter {
                key: key.clone(),
                heard: self.heard_tx.clone(),
            };
            let executor = self.executor.clone();
            self.jobs.spawn(async move {
                executor.recover_accepted_run(row, &reporter).await;
                key
            });
        }
    }
    pub(super) fn dispatch(
        &mut self,
        start: StartScheduleRun,
        admission: StartAdmission,
        make_reporter: &impl Fn(ScheduleRunId, StartAttempt) -> Arc<dyn OutboundDelivery>,
    ) {
        let key = (start.run_id.clone(), start.attempt);
        match admission {
            StartAdmission::Execute => {
                let heard = self.heard_tx.clone();
                let (accepted, deadline) = watch::channel(None);
                let timeout = Duration::from_secs(u64::from(start.run_timeout_seconds.seconds()));
                let executor = self.executor.clone();
                let clock = self.clock.clone();
                let invoked = Arc::new(AtomicBool::new(false));
                self.dispatched_handoffs
                    .insert(key.clone(), Arc::clone(&invoked));
                let (context, target) = watch::channel(None);
                self.targets.insert(key.clone(), target);
                let job_key = key;
                self.jobs.spawn(async move {
                    observe_attempt(
                        context,
                        executor.as_ref(),
                        start,
                        clock.as_ref(),
                        heard,
                        accepted,
                        deadline,
                        timeout,
                        invoked,
                    )
                    .await;
                    job_key
                });
            }
            StartAdmission::Replay(outcomes) => {
                self.kept.tell_again(&key);
                if !outcomes.is_empty() || self.kept.untold(&key).is_some() {
                    if let Some(owed) = &self.owed {
                        owed.clear_owed(&key);
                    }
                    self.schedule_delivery_for(key, make_reporter, outcomes);
                }
            }
            StartAdmission::StoreBusy => {}
        }
    }
}

impl AttemptDriver {
    pub(super) fn finish_job(&mut self, key: &ReportKey) {
        self.targets.remove(key);
        self.dispatched_handoffs.remove(key);
        self.kept.run_ended(key);
    }
    pub(super) fn keep_unstarted_claim(&mut self, key: ReportKey) {
        let failed = ScheduleRunOutcome::StartFailed {
            reason: super::StartFailureReason::MacOffline,
        };
        self.kept.heard(key, failed);
    }
}

#[cfg(test)]
#[path = "schedule_startup_recovery_test.rs"]
mod tests;
