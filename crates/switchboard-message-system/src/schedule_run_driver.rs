#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Admits bounded schedule attempts and reports their ordered outcomes.

use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply,
    schedule_rpc::{
        ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleRunOutcome,
        ScheduleRunReportResult, ScheduleRunTarget, StartScheduleRun, StartScheduleRunReceipt,
        dispatch_start_schedule_run,
    },
};
use futures_util::{StreamExt, stream::FuturesUnordered};
use router_clock::RuntimeClock;
use std::{
    collections::{BTreeSet, VecDeque},
    sync::Arc,
    time::Duration,
};
use std::{future::Future, pin::Pin};
use switchboard_central_link::mac_call_lane::MacCallHandle;
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt};
use tokio::sync::watch;

use crate::schedule_run_port::{ScheduleRunExecutionPort, ScheduleRunFuture, ScheduleRunReporter};
use crate::{CallEnding, CallNotReached, CentralWorkOutcome, CentralWorkPort};

const MAX_RUNNING_ATTEMPTS: usize = 8;
const RECENT_ATTEMPTS: usize = 96;
const REPORT_RETRIES: usize = 4;
const REPORT_BUDGET: Duration = Duration::from_secs(10);
const REPORT_BACKOFF: Duration = Duration::from_secs(1);

pub(crate) async fn run_schedule_calls(
    calls: MacCallHandle,
    this_mac: ScheduleRunTarget,
    executor: Arc<dyn ScheduleRunExecutionPort>,
    central: CentralWorkPort,
    clock: Arc<dyn RuntimeClock>,
    mut stop: watch::Receiver<bool>,
) {
    type AttemptKey = (ScheduleRunId, StartAttempt);
    let mut jobs = FuturesUnordered::<Pin<Box<dyn Future<Output = AttemptKey> + Send>>>::new();
    let mut active = BTreeSet::new();
    let mut recent = VecDeque::new();
    loop {
        tokio::select! {
            biased;
            () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => return,
            Some(key) = jobs.next(), if !jobs.is_empty() => {
                active.remove(&key);
                if recent.len() == RECENT_ATTEMPTS {
                    recent.pop_front();
                }
                recent.push_back(key);
            }
            incoming = calls.next_call() => {
                let Some(incoming) = incoming else { return };
                let (start, receipt) = match validate_start(&this_mac, *incoming.request).await {
                    Ok(start) => start,
                    Err(reason) => {
                        let _ = incoming.answer.refuse(reason);
                        continue;
                    }
                };
                let key = (start.run_id.clone(), start.attempt);
                let duplicate = active.contains(&key) || recent.contains(&key);
                if !duplicate && jobs.len() == MAX_RUNNING_ATTEMPTS {
                    let _ = incoming.answer.refuse(LinkCallRefusal::NotPermitted);
                    continue;
                }
                if incoming.answer.answer(receipt).is_err() || duplicate {
                    continue;
                }
                active.insert(key.clone());
                let executor = executor.clone();
                let reporter = Reporter {
                    central: central.clone(), clock: clock.clone(), target: this_mac.clone(),
                    run_id: start.run_id.clone(), attempt: start.attempt,
                };
                jobs.push(Box::pin(async move {
                    executor.execute(start, &reporter).await;
                    key
                }));
            }
        }
    }
}

async fn validate_start(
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
        };
        checked = Some(start);
        std::future::ready(receipt)
    })
    .await
    .map_err(|_| LinkCallRefusal::WrongTarget)?;
    let start = checked.ok_or(LinkCallRefusal::CentralFault)?;
    Ok((start, MacCallReply::StartScheduleRun(receipt)))
}

struct Reporter {
    central: CentralWorkPort,
    clock: Arc<dyn RuntimeClock>,
    target: ScheduleRunTarget,
    run_id: ScheduleRunId,
    attempt: StartAttempt,
}

impl ScheduleRunReporter for Reporter {
    fn report(&self, outcome: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
        Box::pin(async move {
            let report = ReportScheduleRunOutcome {
                run_id: self.run_id.clone(),
                attempt: self.attempt,
                outcome,
            };
            for retry in 0..=REPORT_RETRIES {
                let deadline = self.clock.monotonic_now().after(REPORT_BUDGET);
                let response = self
                    .central
                    .call::<ReportScheduleRunOutcomeRpc>(
                        self.target.organization_id.clone(),
                        report.clone(),
                        deadline,
                    )
                    .await;
                if !retry_report(response) || retry == REPORT_RETRIES {
                    return;
                }
                self.clock
                    .sleep_until(self.clock.monotonic_now().after(REPORT_BACKOFF))
                    .await;
            }
        })
    }
}

fn retry_report(
    response: CentralWorkOutcome<central_link_protocol::schedule_rpc::ScheduleRunReportReply>,
) -> bool {
    match response {
        CentralWorkOutcome::Answered(reply) => match reply.result {
            ScheduleRunReportResult::Recorded {}
            | ScheduleRunReportResult::AlreadyRecorded {}
            | ScheduleRunReportResult::StaleAttempt {}
            | ScheduleRunReportResult::UnknownRun {} => false,
        },
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::CentralFault)
        | CentralWorkOutcome::NotReached(CallNotReached::LaneFull) => true,
        CentralWorkOutcome::RefusedByLink(refusal) => {
            matches!(refusal.valid_move(), crate::CentralWorkNextMove::Wait)
        }
        CentralWorkOutcome::NotReached(CallNotReached::Ended(ending))
        | CentralWorkOutcome::AnswerLost(ending) => {
            matches!(
                ending,
                CallEnding::Deadline
                    | CallEnding::WriterWindowElapsed
                    | CallEnding::TransportLost
                    | CallEnding::CarrierClosed(_)
                    | CallEnding::SettingsChanged
            )
        }
        CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::WrongTarget
            | LinkCallRefusal::UnknownCall
            | LinkCallRefusal::NotPermitted
            | LinkCallRefusal::AuthorityLapsed { .. }
            | LinkCallRefusal::SessionProofNotAccepted,
        )
        | CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame) => false,
    }
}

#[cfg(test)]
#[path = "schedule_run_driver_test.rs"]
mod tests;
