#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Delivers schedule run outcomes to Central and classifies settled vs deferred replies.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply,
    schedule_rpc::{
        ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleRunOutcome,
        ScheduleRunReportReply, ScheduleRunReportResult, ScheduleRunTarget, StartScheduleRun,
        StartScheduleRunAdmission, StartScheduleRunReceipt, dispatch_start_schedule_run,
    },
};
use futures_util::future::BoxFuture;
use router_clock::{ClockInstant, RuntimeClock};
use switchboard_central_link::{
    central_call_lane::CentralCallHandle, mac_call_lane::MacCallHandle,
};
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt};
use switchboard_machine_core_store::{ScheduleAttemptStoreError, ScheduleOutcomeWrite};
use tokio::sync::{Semaphore, mpsc, watch};

use crate::central_work_port::call_on_own_lane;
use crate::schedule_attempt_book::ScheduleAttemptStorePort;
use crate::schedule_kept_outcomes::{KeptRun, ReportKey};
use crate::schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter};
use crate::{CallEnding, CallNotReached, CentralWorkOutcome};

/// An outcome as the run's observer heard it.
pub(crate) type HeardOutcome = (ReportKey, ScheduleRunOutcome);

pub(crate) struct ReportTaskDone {
    pub(crate) key: ReportKey,
    pub(crate) progressed: bool,
    /// How many of a kept run's outcomes Central has now answered for.
    pub(crate) told: usize,
}

pub(crate) struct ReceivedCall {
    pub(crate) request: Box<MacCall>,
    pub(crate) reply: Box<dyn FnOnce(Result<MacCallReply, LinkCallRefusal>) + Send>,
}

pub(crate) trait MacCallSource {
    fn next_call(&mut self) -> BoxFuture<'_, Option<ReceivedCall>>;

    /// Refuses every call that was not taken yet, and every later one.
    fn refuse_the_rest(&mut self);
}

impl MacCallSource for MacCallHandle {
    fn next_call(&mut self) -> BoxFuture<'_, Option<ReceivedCall>> {
        Box::pin(async move {
            MacCallHandle::next_call(self)
                .await
                .map(|incoming| ReceivedCall {
                    request: incoming.request,
                    reply: Box::new(move |outcome| match outcome {
                        Ok(reply) => {
                            let _ = incoming.answer.answer(reply);
                        }
                        Err(reason) => {
                            let _ = incoming.answer.refuse(reason);
                        }
                    }),
                })
        })
    }

    fn refuse_the_rest(&mut self) {
        self.close_permanently();
    }
}

pub(crate) async fn validate_start(
    target: &ScheduleRunTarget,
    request: MacCall,
) -> Result<(StartScheduleRun, MacCallReply), LinkCallRefusal> {
    let MacCall::StartScheduleRun(envelope) = request else {
        return Err(LinkCallRefusal::UnknownCall);
    };
    let mut checked = None;
    let receipt = dispatch_start_schedule_run(target, envelope, |start| {
        let receipt = StartScheduleRunReceipt {
            run_id: start.run_id.clone(),
            attempt: start.attempt,
            admission: StartScheduleRunAdmission::Accepted,
        };
        checked = Some(start);
        std::future::ready(receipt)
    })
    .await
    .map_err(|_| LinkCallRefusal::WrongTarget)?;
    let start = checked.ok_or(LinkCallRefusal::CentralFault)?;
    Ok((start, MacCallReply::StartScheduleRun(receipt)))
}

#[expect(
    clippy::too_many_arguments,
    reason = "observer coordinates execution, clock, channels, invocation flag, and timeout"
)]
pub(crate) async fn observe_attempt(
    context: watch::Sender<Option<switchboard_machine_core_store::AcceptedTurnContext>>,
    executor: &dyn ScheduleRunExecutionPort,
    start: StartScheduleRun,
    clock: &dyn RuntimeClock,
    heard: mpsc::UnboundedSender<HeardOutcome>,
    accepted: watch::Sender<Option<ClockInstant>>,
    mut deadline: watch::Receiver<Option<ClockInstant>>,
    timeout: Duration,
    invoked: Arc<AtomicBool>,
) {
    let reporter = ObservedReporter {
        session: start.session_id.as_str().to_owned(),
        child: std::sync::OnceLock::new(),
        context,
        acceptance: std::sync::OnceLock::new(),
        key: (start.run_id.clone(), start.attempt),
        heard,
        clock,
        accepted,
        timeout,
        invoked,
    };
    // Dropping the observer releases the slot without cancelling the provider turn.
    tokio::select! {
        biased;
        () = async {
            let at = deadline.wait_for(Option::is_some).await.ok().and_then(|next| *next);
            if let Some(at) = at { clock.sleep_until(at).await; }
        } => {}
        () = executor.execute(start, &reporter) => {}
    }
}

struct ObservedReporter<'run> {
    session: String,
    child: std::sync::OnceLock<String>,
    context: watch::Sender<Option<switchboard_machine_core_store::AcceptedTurnContext>>,
    acceptance: std::sync::OnceLock<ScheduleRunOutcome>,
    key: ReportKey,
    heard: mpsc::UnboundedSender<HeardOutcome>,
    clock: &'run dyn RuntimeClock,
    accepted: watch::Sender<Option<ClockInstant>>,
    timeout: Duration,
    invoked: Arc<AtomicBool>,
}

impl ScheduleRunReporter for ObservedReporter<'_> {
    fn observe_child(&self, session: &str) {
        let _ = self.child.set(session.to_owned());
    }
    fn observe_target(&self, endpoint_id: String, turn_id: Option<String>) {
        self.context.send_modify(|slot| {
            let deadline_at_ms = slot.as_ref().map_or(0, |target| target.deadline_at_ms);
            *slot = Some(switchboard_machine_core_store::AcceptedTurnContext {
                session_id: self.child.get().unwrap_or(&self.session).clone(),
                endpoint_id,
                turn_id,
                deadline_at_ms,
            });
        });
        if let Some(accepted) = self.acceptance.get() {
            let _ = self.heard.send((self.key.clone(), accepted.clone()));
        }
    }
    fn mark_submission_started(&self) {
        self.invoked.store(true, Ordering::SeqCst);
    }

    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
        self.invoked.store(true, Ordering::SeqCst);
        Box::pin(async move {
            let now = self.clock.monotonic_now();
            if matches!(outcome, ScheduleRunOutcome::TurnAccepted { .. })
                && self.accepted.borrow().is_none()
            {
                let deadline =
                    self.clock.utc_now().timestamp_millis().saturating_add(
                        i64::try_from(self.timeout.as_millis()).unwrap_or(i64::MAX),
                    );
                self.context.send_modify(|slot| {
                    if let Some(target) = slot {
                        target.deadline_at_ms = deadline;
                    }
                });
                let _ = self.acceptance.set(outcome.clone());
                self.accepted.send_replace(Some(now.after(self.timeout)));
            }
            // Handed over without waiting, so a slow disk cannot stall the turn's observer.
            let _ = self.heard.send((self.key.clone(), outcome));
        })
    }
}

/// Offers the disk every outcome of these runs once and says how many of each it has. A disk that
/// refuses one write is not asked for the others: each could wait a second for its lock.
pub(crate) async fn save_runs(
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    runs: Vec<(ReportKey, KeptRun)>,
) -> Vec<(ReportKey, usize)> {
    let mut saved = Vec::new();
    for (key, run) in runs {
        let mut count = 0;
        for outcome in &run.outcomes {
            match store
                .record_context(
                    &key.0,
                    key.1,
                    outcome,
                    clock.utc_now(),
                    run.context.as_ref(),
                )
                .await
            {
                Ok(
                    ScheduleOutcomeWrite::Recorded { .. }
                    | ScheduleOutcomeWrite::Duplicate
                    | ScheduleOutcomeWrite::StaleAttempt,
                ) => count += 1,
                Err(ScheduleAttemptStoreError::Storage(_)) => {
                    tracing::warn!("the disk does not take schedule outcomes; trying again");
                    saved.push((key, count));
                    return saved;
                }
                Err(
                    ScheduleAttemptStoreError::Corrupt | ScheduleAttemptStoreError::InvalidOutcome,
                ) => {
                    tracing::warn!(
                        run_id = key.0.as_str(),
                        "a schedule run's row takes no outcome"
                    );
                    break;
                }
            }
        }
        if run.told > 0 && count == run.outcomes.len() {
            acknowledge_outcome(store, clock, &key.0, key.1, run.told).await;
        }
        saved.push((key, count));
    }
    saved
}

/// Tells Central the outcomes of a kept run it has not heard, in order.
pub(crate) async fn tell_kept_run(
    reporter: &dyn OutboundDelivery,
    run: &KeptRun,
    mut told: impl FnMut(usize),
) {
    for (index, outcome) in run.outcomes.iter().enumerate().skip(run.told) {
        if !reporter.deliver(outcome.clone()).await {
            return;
        }
        told(index + 1);
    }
}

/// Tells Central a kept run until it has answered for every outcome. What it did not take is
/// offered again after `pause`.
pub(crate) async fn tell_until_known(
    reporter: &dyn OutboundDelivery,
    clock: &dyn RuntimeClock,
    mut run: KeptRun,
    pause: Duration,
    mut told: impl FnMut(usize),
) {
    loop {
        let mut reached = run.told;
        tell_kept_run(reporter, &run, |count| {
            reached = count;
            told(count);
        })
        .await;
        run.told = reached;
        if run.told >= run.outcomes.len() {
            return;
        }
        clock.sleep_until(clock.monotonic_now().after(pause)).await;
    }
}

pub(crate) async fn acknowledge_outcome(
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    run_id: &ScheduleRunId,
    attempt: StartAttempt,
    count: usize,
) -> bool {
    if store
        .mark_acknowledged(run_id, attempt, count, clock.utc_now())
        .await
        .is_ok()
    {
        true
    } else {
        tracing::warn!("could not mark schedule outcome acknowledged");
        false
    }
}

/// Brings Central up to date on one run: from what this Mac still keeps of it, or else from the
/// disk.
pub(crate) async fn deliver_for_key(
    reporter: &dyn OutboundDelivery,
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    key: ReportKey,
    kept: Option<KeptRun>,
    explicit_replay: Vec<ScheduleRunOutcome>,
) -> ReportTaskDone {
    if let Some(run) = kept {
        let mut told = run.told;
        tell_kept_run(reporter, &run, |count| told = count).await;
        let progressed = told > run.told;
        if progressed {
            acknowledge_outcome(store, clock, &key.0, key.1, told).await;
        }
        return ReportTaskDone {
            key,
            progressed,
            told,
        };
    }
    let mut progressed = false;
    match store.pending_for(&key.0, key.1).await {
        Ok(Some(pending)) => {
            (_, progressed) = deliver_pending_list(
                reporter,
                store,
                clock,
                &pending.run_id,
                pending.attempt,
                pending.acknowledged_count,
                pending.outcomes,
            )
            .await;
        }
        Ok(None) => {
            for outcome in explicit_replay {
                if !reporter.deliver(outcome).await {
                    break;
                }
            }
        }
        Err(_) => tracing::warn!("could not read a schedule run's unacknowledged outcomes"),
    }
    ReportTaskDone {
        key,
        progressed,
        told: 0,
    }
}

pub(crate) async fn deliver_pending_list(
    reporter: &dyn OutboundDelivery,
    store: &dyn ScheduleAttemptStorePort,
    clock: &dyn RuntimeClock,
    run_id: &ScheduleRunId,
    attempt: StartAttempt,
    acknowledged_count: usize,
    outcomes: Vec<ScheduleRunOutcome>,
) -> (bool, bool) {
    let mut progressed = false;
    for (offset, outcome) in outcomes.into_iter().enumerate() {
        if !reporter.deliver(outcome).await {
            return (false, progressed);
        }
        let count = acknowledged_count + offset + 1;
        progressed |= acknowledge_outcome(store, clock, run_id, attempt, count).await;
    }
    (true, progressed)
}

const REPORT_RETRIES: usize = 4;
const REPORT_BUDGET: Duration = Duration::from_secs(10);
const REPORT_BACKOFF: Duration = Duration::from_secs(1);

pub(crate) trait OutboundDelivery: Send + Sync {
    /// Returns `true` ONLY when Central definitively disposed of the report.
    fn deliver(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, bool>;
}

pub(crate) struct Reporter {
    /// The unit's own lane: a stopping unit still reports on it.
    pub(crate) central: CentralCallHandle,
    /// Reports queue here for their share of the lane, which refuses a call when it is full.
    pub(crate) places: Arc<Semaphore>,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    pub(crate) target: ScheduleRunTarget,
    pub(crate) run_id: ScheduleRunId,
    pub(crate) attempt: StartAttempt,
}

impl OutboundDelivery for Reporter {
    fn deliver(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let report = ReportScheduleRunOutcome {
                run_id: self.run_id.clone(),
                attempt: self.attempt,
                outcome,
            };
            for retry in 0..=REPORT_RETRIES {
                let Ok(place) = self.places.acquire().await else {
                    return false;
                };
                let deadline = self.clock.monotonic_now().after(REPORT_BUDGET);
                let response = call_on_own_lane::<ReportScheduleRunOutcomeRpc>(
                    &self.central,
                    self.target.organization_id.clone(),
                    report.clone(),
                    deadline,
                )
                .await;
                drop(place);
                match classify_report(response) {
                    ReportDisposition::Settled => return true,
                    ReportDisposition::Defer => return false,
                    ReportDisposition::RetryNow if retry == REPORT_RETRIES => return false,
                    ReportDisposition::RetryNow => {}
                }
                self.clock
                    .sleep_until(self.clock.monotonic_now().after(REPORT_BACKOFF))
                    .await;
            }
            false
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReportDisposition {
    /// Central definitively answered or permanently rejected this report; mark acknowledged.
    Settled,
    /// Transient transport/server fault on the current link; retry shortly.
    RetryNow,
    /// Interrupted or lapsed link; stop retrying now WITHOUT advancing acknowledged_count.
    Defer,
}

pub(crate) fn classify_report(
    response: CentralWorkOutcome<ScheduleRunReportReply>,
) -> ReportDisposition {
    match response {
        CentralWorkOutcome::Answered(reply) => match reply.result {
            ScheduleRunReportResult::Recorded {}
            | ScheduleRunReportResult::AlreadyRecorded {}
            | ScheduleRunReportResult::StaleAttempt {}
            | ScheduleRunReportResult::UnknownRun {} => ReportDisposition::Settled,
        },
        CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::WrongTarget
            | LinkCallRefusal::UnknownCall
            | LinkCallRefusal::NotPermitted,
        )
        | CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame) => {
            ReportDisposition::Settled
        }
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::CentralFault)
        | CentralWorkOutcome::NotReached(CallNotReached::LaneFull) => ReportDisposition::RetryNow,
        CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::AuthorityLapsed { .. } | LinkCallRefusal::SessionProofNotAccepted,
        ) => ReportDisposition::Defer,
        CentralWorkOutcome::RefusedByLink(refusal) => match refusal.valid_move() {
            crate::CentralWorkNextMove::Wait => ReportDisposition::RetryNow,
            crate::CentralWorkNextMove::EnrollThisMac
            | crate::CentralWorkNextMove::EnrollThisMacAgain
            | crate::CentralWorkNextMove::NoneForThisRun => ReportDisposition::Defer,
        },
        CentralWorkOutcome::NotReached(CallNotReached::Ended(ending))
        | CentralWorkOutcome::AnswerLost(ending) => match ending {
            CallEnding::Deadline
            | CallEnding::WriterWindowElapsed
            | CallEnding::TransportLost
            | CallEnding::CarrierClosed(_)
            | CallEnding::SettingsChanged => ReportDisposition::RetryNow,
            CallEnding::InvalidFrame
            | CallEnding::EnrollmentEnded(_)
            | CallEnding::DeliveryConsumerStalled
            | CallEnding::Shutdown
            | CallEnding::DriverDropped
            | CallEnding::CallerCancelled => ReportDisposition::Defer,
        },
    }
}
