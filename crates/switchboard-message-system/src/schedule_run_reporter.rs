#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Delivers schedule run outcomes to Central and classifies settled vs deferred replies.

use std::{sync::Arc, time::Duration};

use central_link_protocol::{
    LinkCallRefusal,
    schedule_rpc::{
        ReportScheduleRunOutcome, ReportScheduleRunOutcomeRpc, ScheduleRunOutcome,
        ScheduleRunReportReply, ScheduleRunReportResult, ScheduleRunTarget,
    },
};
use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use switchboard_coordination_ports::schedule_tools::{ScheduleRunId, StartAttempt};

use crate::{CallEnding, CallNotReached, CentralWorkOutcome, CentralWorkPort};

const REPORT_RETRIES: usize = 4;
const REPORT_BUDGET: Duration = Duration::from_secs(10);
const REPORT_BACKOFF: Duration = Duration::from_secs(1);

pub(crate) trait OutboundDelivery: Send + Sync {
    /// Returns `true` ONLY when Central definitively disposed of the report.
    fn deliver(&self, outcome: ScheduleRunOutcome) -> BoxFuture<'_, bool>;
}

pub(crate) struct Reporter {
    pub(crate) central: CentralWorkPort,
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
                let deadline = self.clock.monotonic_now().after(REPORT_BUDGET);
                let response = self
                    .central
                    .call::<ReportScheduleRunOutcomeRpc>(
                        self.target.organization_id.clone(),
                        report.clone(),
                        deadline,
                    )
                    .await;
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
