//! Own the busy run's batch until submission settles.
use super::{
    AfterDrain, ApprovalNoticeAdapter, ApprovalNoticeDelivery, ApprovalRequestId, CentralSessionId,
    DrainSettlement, NoticeBatch, ParentRun, RunState, SessionRef, SessionSnapshot,
    batched_notice_prompt, run_state, watch,
};

impl ApprovalNoticeAdapter {
    pub(super) fn spawn_drain_when_idle(
        &self,
        session: CentralSessionId,
        target: SessionRef,
        run: ParentRun,
        snapshots: watch::Receiver<SessionSnapshot>,
    ) {
        if self
            .0
            .supervisor
            .services
            .central_registration_stop
            .is_cancelled()
        {
            self.forget_gone_run(&session, run);
            return;
        }
        // The watcher owns the first idle boundary after this notice, tracked in
        // `operation_tasks` so Host shutdown ends and drains it.
        let adapter = self.clone();
        self.0
            .supervisor
            .services
            .operation_tasks
            .spawn(async move {
                adapter
                    .drain_when_idle(session, target, run, snapshots)
                    .await;
            });
    }

    /// Drops the gone `run`'s queue. Its ids stay only in Central, which holds every request
    /// until it is answered and offers the unread ones again. Logs a warning naming the dropped
    /// ids unless the Router itself is stopping.
    pub(super) fn forget_gone_run(&self, session: &CentralSessionId, run: ParentRun) {
        self.forget_gone_run_with_batch(session, run, None);
    }

    fn forget_gone_run_with_batch(
        &self,
        session: &CentralSessionId,
        run: ParentRun,
        out: Option<NoticeBatch<ApprovalRequestId>>,
    ) {
        let pending = self.state().busy.discard(session, run);
        let dropped = match (out, pending) {
            (Some(out), Some(pending)) => Some(out.merge(pending)),
            (Some(batch), None) | (None, Some(batch)) => Some(batch),
            (None, None) => None,
        };
        if self.is_stopping() {
            return;
        }
        if let Some(batch) = dropped
            && !batch.is_empty()
        {
            log_dropped_run_ended(session, &batch);
        }
    }

    /// One watcher per queued run: at each idle boundary of that exact run, one batched prompt.
    /// After a batch is handed back it waits for the run to change; when an earlier send on the
    /// session's binding held it, also for that hold's release, which the run's snapshot does
    /// not show. It never spins and never sleeps through the boundary it waits for. When the
    /// run is gone its queue is dropped; it stops once nothing waits.
    pub(super) async fn drain_when_idle(
        &self,
        session: CentralSessionId,
        target: SessionRef,
        run: ParentRun,
        mut snapshots: watch::Receiver<SessionSnapshot>,
    ) {
        let stop = self.0.supervisor.services.central_registration_stop.clone();
        let mut eligibility = self.0.supervisor.dispatch_eligibility(&target.endpoint);
        loop {
            if stop.is_cancelled() {
                return self.forget_gone_run(&session, run);
            }
            let state = run_state(&snapshots.borrow_and_update(), run);
            match state {
                RunState::Gone => return self.forget_gone_run(&session, run),
                RunState::Busy => {
                    tokio::select! {
                        biased;
                        () = stop.cancelled() => return self.forget_gone_run(&session, run),
                        changed = snapshots.changed() => {
                            if changed.is_err() {
                                return self.forget_gone_run(&session, run);
                            }
                        }
                    }
                    continue;
                }
                RunState::Idle => {}
            }
            let taken = self.state().busy.take(&session, run);
            let Some(mut batch) = taken else {
                return;
            };
            #[cfg(any(test, feature = "test-support"))]
            if let Some(pauses) = &self.0.pauses {
                pauses.before_drain_submits(batch.ids()).await;
            }
            let mut claims = std::collections::BTreeMap::new();
            let mut ids = batch.ids().to_vec();
            ids.sort();
            let clock = self.0.supervisor.clock();
            for id in ids {
                let claim = self.0.book.claim(&session, &id, clock.as_ref()).await;
                let claim = match claim {
                    Err(ApprovalNoticeDelivery::Kept) => {
                        self.0.book.claim(&session, &id, clock.as_ref()).await
                    }
                    other => other,
                };
                if let Ok(guard) = claim {
                    claims.insert(id, guard);
                }
            }
            batch.retain_ids(|id| claims.contains_key(id));
            if batch.ids().is_empty() && !batch.overflowed() {
                if self
                    .state()
                    .busy
                    .settle(&session, run, batch, DrainSettlement::Accepted)
                    == AfterDrain::Done
                {
                    return;
                }
                continue;
            }
            // Seen before the submission: a hold released after a refusal wakes the wait below.
            eligibility.borrow_and_update();
            for claim in claims.values_mut() {
                claim.submitting();
            }
            let ending = self
                .submit(&target, run, batched_notice_prompt(&batch))
                .await;
            let settlement = match ending.settlement {
                // A refusal with no effect on a run that is no longer the session's: the run
                // ended under the prompt, and its queue goes with it.
                DrainSettlement::Definite if self.current_run(&target) != Some(run) => {
                    DrainSettlement::Terminal
                }
                settlement @ (DrainSettlement::Accepted
                | DrainSettlement::BusyRace
                | DrainSettlement::Definite
                | DrainSettlement::Uncertain
                | DrainSettlement::Terminal) => settlement,
            };
            #[cfg(any(test, feature = "test-support"))]
            if let Some(pauses) = &self.0.pauses {
                pauses.before_drain_settles(batch.ids(), settlement).await;
            }
            let after = match settlement {
                DrainSettlement::Terminal => {
                    self.forget_gone_run_with_batch(&session, run, Some(batch));
                    AfterDrain::Done
                }
                DrainSettlement::Definite => {
                    let dropped = batch.clone();
                    let after = self.state().busy.settle(&session, run, batch, settlement);
                    if !dropped.is_empty() {
                        log_dropped_prompt_refused(&session, &dropped);
                    }
                    after
                }
                DrainSettlement::BusyRace => {
                    let dropped = batch.clone();
                    let after = self.state().busy.settle(&session, run, batch, settlement);
                    if after == AfterDrain::Done && !dropped.is_empty() && !self.is_stopping() {
                        log_dropped_run_ended(&session, &dropped);
                    }
                    after
                }
                DrainSettlement::Accepted | DrainSettlement::Uncertain => {
                    self.state().busy.settle(&session, run, batch, settlement)
                }
            };
            let answer = match settlement {
                DrainSettlement::Accepted => ApprovalNoticeDelivery::Received,
                DrainSettlement::BusyRace => ApprovalNoticeDelivery::Kept,
                DrainSettlement::Uncertain => ApprovalNoticeDelivery::NotKnown,
                DrainSettlement::Terminal | DrainSettlement::Definite => {
                    ApprovalNoticeDelivery::Failed
                }
            };
            for claim in claims.into_values() {
                claim.finish(answer);
            }
            match after {
                AfterDrain::Done => return,
                AfterDrain::WaitForIdle => {
                    let changed = if ending.wait_for_hold_release {
                        tokio::select! {
                            biased;
                            () = stop.cancelled() => return self.forget_gone_run(&session, run),
                            changed = snapshots.changed() => changed,
                            Ok(()) = eligibility.changed() => Ok(()),
                        }
                    } else {
                        tokio::select! {
                            biased;
                            () = stop.cancelled() => return self.forget_gone_run(&session, run),
                            changed = snapshots.changed() => changed,
                        }
                    };
                    if changed.is_err() {
                        return self.forget_gone_run(&session, run);
                    }
                }
            }
        }
    }
}

fn log_dropped_run_ended(session: &CentralSessionId, batch: &NoticeBatch<ApprovalRequestId>) {
    let ids = super::wake::format_request_ids(batch);
    tracing::warn!(
        session = %session,
        request_ids = %ids,
        overflowed = batch.overflowed(),
        "approval notices dropped: the Lead's run ended"
    );
}

fn log_dropped_prompt_refused(session: &CentralSessionId, batch: &NoticeBatch<ApprovalRequestId>) {
    let ids = super::wake::format_request_ids(batch);
    tracing::warn!(
        session = %session,
        request_ids = %ids,
        overflowed = batch.overflowed(),
        "approval notices dropped: the prompt was refused"
    );
}
