#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Handover of kept wakes to local harness sessions: one spawned `JoinSet` task per target
//! session's line, side by side across sessions, without an artificial per-mark deadline.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

use router_clock::RuntimeClock;
#[cfg(test)]
use switchboard_machine_core_store::InboxStoreError;
use switchboard_machine_core_store::{
    HandoffCommit, HandoffReceiptState, WakeHandoff, WakeHandoffRow,
};
use tokio::{
    sync::{mpsc, watch},
    task::{JoinError, JoinSet},
};
#[cfg(test)]
use workspace_ids::WakeId;
use workspace_ids::{MessageId, SessionRef};
#[cfg(test)]
use workspace_model::{PostText, Timestamp};

#[path = "wake_handover_line.rs"]
mod line;

#[cfg(test)]
use line::{ClaimFault, REOPEN_RETRY_BACKOFF, SaveFault, TestFaults};
use line::{
    LineContext, LineOutcome, WakeSettlement, compare, run_session_line,
    settle_before_stop_with_report,
};
pub use line::{
    MessageDelivery, MessageRefusal, WakeDeliveryFuture, WakeDeliveryPort, WakeDeliveryRequest,
    WakeHandoverOutcome, WakeHandoverUncertain,
};

use crate::{
    custody_operator::inbox_scan,
    custody_run_group::{CustodyRunState, wait_for_stop},
    flush_marks::next_mark_after,
    offer_taker::SharedRecipientInbox,
    recipient_inbox::InboxCustodyError,
};

type ReportFailure<'report> = &'report mut (dyn FnMut(InboxCustodyError) + Send);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RunningLineMark {
    NoMarkPassed,
    MarkPassedWhileRunning,
}

pub(super) struct WakeHandoverRunner {
    port: Option<Arc<dyn WakeDeliveryPort>>,
    inbox: SharedRecipientInbox,
    clock: Arc<dyn RuntimeClock>,
    stop: watch::Receiver<CustodyRunState>,
    first_mark: runtime_primitives::SyncTime,
    startup_recovery_done: bool,
    open_saves: BTreeMap<SessionRef, VecDeque<(MessageId, WakeSettlement)>>,
    #[cfg(test)]
    scan_failure: Option<InboxStoreError>,
    #[cfg(test)]
    faults: Arc<std::sync::Mutex<TestFaults>>,
}

impl WakeHandoverRunner {
    pub(super) fn new(
        port: Option<Arc<dyn WakeDeliveryPort>>,
        inbox: SharedRecipientInbox,
        clock: Arc<dyn RuntimeClock>,
        stop: watch::Receiver<CustodyRunState>,
    ) -> Self {
        let first_mark = next_mark_after(clock.now());
        Self {
            port,
            inbox,
            clock,
            stop,
            first_mark,
            startup_recovery_done: false,
            open_saves: BTreeMap::new(),
            #[cfg(test)]
            scan_failure: None,
            #[cfg(test)]
            faults: Arc::new(std::sync::Mutex::new(TestFaults::default())),
        }
    }

    pub(super) async fn run(mut self, mut report: impl FnMut(InboxCustodyError) + Send) {
        let Some(port) = self.port.take() else {
            return;
        };
        let mut mark = self.first_mark;
        self.recover_writing(&mut report).await;

        let (error_tx, mut error_rx) = mpsc::unbounded_channel();
        let mut lines: JoinSet<LineOutcome> = JoinSet::new();
        let mut running_sessions: BTreeMap<SessionRef, RunningLineMark> = BTreeMap::new();

        loop {
            let mark_sleep = self.clock.sleep_until(self.clock.wall_deadline(mark));
            tokio::select! {
                biased;
                () = wait_for_stop(&mut self.stop) => break,
                Some(error) = error_rx.recv() => report(error),
                Some(joined) = lines.join_next(), if !lines.is_empty() => {
                    self.handle_line_exit(
                        joined,
                        &port,
                        &error_tx,
                        &mut lines,
                        &mut running_sessions,
                        &mut report,
                    )
                    .await;
                }
                () = mark_sleep => {
                    let now = self.clock.now();
                    if now < mark {
                        continue;
                    }
                    self.start_mark_lines(
                        &port,
                        &error_tx,
                        &mut lines,
                        &mut running_sessions,
                        &mut report,
                    )
                    .await;
                    mark = next_mark_after(now);
                }
            }
        }

        // Never abort running lines: every line observes stop itself and finishes any
        // in-progress save before returning.
        while !lines.is_empty() {
            tokio::select! {
                biased;
                Some(error) = error_rx.recv() => report(error),
                Some(joined) = lines.join_next() => {
                    let _ = self.record_line_exit(joined, &mut running_sessions);
                    #[cfg(test)]
                    {
                        self.sync_test_state(&running_sessions);
                        if let Ok(mut faults) = self.faults.lock() {
                            faults.line_exits += 1;
                        }
                    }
                }
            }
        }
        drop(error_tx);
        while let Ok(error) = error_rx.try_recv() {
            report(error);
        }
        self.drain_open_saves_on_stop(&mut report).await;
    }

    fn record_line_exit(
        &mut self,
        joined: Result<LineOutcome, JoinError>,
        running_sessions: &mut BTreeMap<SessionRef, RunningLineMark>,
    ) -> Option<(SessionRef, RunningLineMark)> {
        match joined {
            Ok(outcome) => {
                let mark_state = running_sessions
                    .remove(&outcome.target)
                    .unwrap_or(RunningLineMark::NoMarkPassed);
                if !outcome.unsettled.is_empty() {
                    self.open_saves
                        .entry(outcome.target.clone())
                        .or_default()
                        .extend(outcome.unsettled);
                }
                Some((outcome.target, mark_state))
            }
            Err(join_error) => {
                if join_error.is_panic() {
                    std::panic::resume_unwind(join_error.into_panic());
                }
                None
            }
        }
    }

    async fn handle_line_exit(
        &mut self,
        joined: Result<LineOutcome, JoinError>,
        port: &Arc<dyn WakeDeliveryPort>,
        error_tx: &mpsc::UnboundedSender<InboxCustodyError>,
        lines: &mut JoinSet<LineOutcome>,
        running_sessions: &mut BTreeMap<SessionRef, RunningLineMark>,
        report: ReportFailure<'_>,
    ) {
        if let Some((target, RunningLineMark::MarkPassedWhileRunning)) =
            self.record_line_exit(joined, running_sessions)
            && !self.stop.borrow().stopped
        {
            self.start_session_lines(
                Some(&target),
                port,
                error_tx,
                lines,
                running_sessions,
                report,
            )
            .await;
        }
        #[cfg(test)]
        {
            self.sync_test_state(running_sessions);
            if let Ok(mut faults) = self.faults.lock() {
                faults.line_exits += 1;
            }
        }
    }

    #[cfg(test)]
    fn sync_test_state(&self, running_sessions: &BTreeMap<SessionRef, RunningLineMark>) {
        if let Ok(mut faults) = self.faults.lock() {
            faults.running_lines = running_sessions.len();
            faults.open_save_sessions = self.open_saves.keys().cloned().collect();
        }
    }

    async fn recover_writing(&mut self, report: ReportFailure<'_>) {
        let Ok(rows) = self.scan(report).await else {
            return;
        };
        for row in rows {
            if matches!(row.handoff, WakeHandoff::Writing { .. }) {
                let settlement = WakeSettlement {
                    target: row.target.clone(),
                    expected: row.handoff,
                    next: WakeHandoff::NotKnown {
                        receipt: HandoffReceiptState::Owed,
                    },
                };
                match compare(
                    &self.inbox,
                    &self.clock,
                    &row.message_id,
                    &settlement.target,
                    settlement.expected,
                    settlement.next,
                )
                .await
                {
                    Ok(HandoffCommit::Committed | HandoffCommit::ChangedSinceRead) => {}
                    Err(error) => {
                        self.open_saves
                            .entry(row.target)
                            .or_default()
                            .push_back((row.message_id, settlement));
                        report(error.into());
                    }
                }
            }
        }
        self.startup_recovery_done = true;
    }

    async fn start_mark_lines(
        &mut self,
        port: &Arc<dyn WakeDeliveryPort>,
        error_tx: &mpsc::UnboundedSender<InboxCustodyError>,
        lines: &mut JoinSet<LineOutcome>,
        running_sessions: &mut BTreeMap<SessionRef, RunningLineMark>,
        report: ReportFailure<'_>,
    ) {
        // Remember this mark for every running session before scanning, so even a failed
        // mark scan triggers one fresh catch-up check when a running line finishes.
        for state in running_sessions.values_mut() {
            *state = RunningLineMark::MarkPassedWhileRunning;
        }
        if !self.startup_recovery_done {
            self.recover_writing(report).await;
            if !self.startup_recovery_done {
                #[cfg(test)]
                if let Ok(mut faults) = self.faults.lock() {
                    faults.marks_started += 1;
                }
                return;
            }
        }
        self.start_session_lines(None, port, error_tx, lines, running_sessions, report)
            .await;
        #[cfg(test)]
        if let Ok(mut faults) = self.faults.lock() {
            faults.marks_started += 1;
        }
    }

    async fn start_session_lines(
        &mut self,
        only_target: Option<&SessionRef>,
        port: &Arc<dyn WakeDeliveryPort>,
        error_tx: &mpsc::UnboundedSender<InboxCustodyError>,
        lines: &mut JoinSet<LineOutcome>,
        running_sessions: &mut BTreeMap<SessionRef, RunningLineMark>,
        report: ReportFailure<'_>,
    ) {
        if self.stop.borrow().stopped {
            return;
        }
        let Ok(rows) = self.scan(report).await else {
            return;
        };
        if self.stop.borrow().stopped {
            return;
        }

        let mut waiting_by_session: BTreeMap<SessionRef, VecDeque<WakeHandoffRow>> =
            BTreeMap::new();
        for row in rows.into_iter().filter(|row| {
            row.handoff == WakeHandoff::Waiting
                && only_target.is_none_or(|target| &row.target == target)
        }) {
            waiting_by_session
                .entry(row.target.clone())
                .or_default()
                .push_back(row);
        }

        let mut sessions_to_start: BTreeSet<SessionRef> =
            waiting_by_session.keys().cloned().collect();
        for target in self.open_saves.keys() {
            if only_target.is_none_or(|only| target == only) {
                sessions_to_start.insert(target.clone());
            }
        }

        for target in sessions_to_start {
            if running_sessions.contains_key(&target) {
                continue;
            }
            let open_saves = self.open_saves.remove(&target).unwrap_or_default();
            let line = waiting_by_session.remove(&target).unwrap_or_default();
            let ctx = LineContext {
                port: Arc::clone(port),
                inbox: self.inbox.clone(),
                clock: Arc::clone(&self.clock),
                stop: self.stop.clone(),
                error_tx: error_tx.clone(),
                #[cfg(test)]
                faults: Arc::clone(&self.faults),
            };
            running_sessions.insert(target.clone(), RunningLineMark::NoMarkPassed);
            #[cfg(test)]
            if let Ok(mut faults) = self.faults.lock() {
                *faults.line_generations.entry(target.clone()).or_insert(0) += 1;
            }
            lines.spawn(run_session_line(ctx, target, open_saves, line));
        }
        #[cfg(test)]
        self.sync_test_state(running_sessions);
    }

    async fn scan(&mut self, report: ReportFailure<'_>) -> Result<Vec<WakeHandoffRow>, ()> {
        #[cfg(test)]
        if let Some(error) = self.scan_failure.take().or_else(|| {
            self.faults
                .lock()
                .ok()
                .and_then(|mut f| f.scan_failures.pop_front())
        }) {
            report(error.into());
            return Err(());
        }
        let mut inbox = self.inbox.lock().await;
        match inbox.store.scan_unfinished_wake_handoffs().await {
            Ok(scan) => Ok(inbox_scan(scan, &mut inbox.operator_events)),
            Err(error) => {
                report(error.into());
                Err(())
            }
        }
    }

    async fn drain_open_saves_on_stop(&mut self, report: ReportFailure<'_>) {
        for (_, mut saves) in std::mem::take(&mut self.open_saves) {
            while let Some((id, settlement)) = saves.pop_front() {
                settle_before_stop_with_report(
                    &self.inbox,
                    &self.clock,
                    #[cfg(test)]
                    &self.faults,
                    &id,
                    &settlement,
                    report,
                )
                .await;
            }
        }
    }
}

#[cfg(test)]
#[path = "wake_handover_test.rs"]
mod tests;
