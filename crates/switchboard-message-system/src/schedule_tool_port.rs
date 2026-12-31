#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Executes schedule tools over the enrolled Mac's work link.

use std::{sync::Arc, time::Duration};

use central_link_protocol::{
    LinkCallRefusal,
    schedule_rpc::{ScheduleCommandRpc, ScheduleSessionCall},
};
use router_clock::RuntimeClock;
use switchboard_coordination_ports::schedule_tools::{
    AdmittedLocalSession, LostAnswer, ScheduleAnswer, ScheduleCoordinationPort, ScheduleOperation,
    ScheduleOperationFuture, ScheduleResult, ScheduleToolRefusal,
};

use crate::wake_tool_port::{LocalSessionProofProvider, WakeToolRefusal};
use crate::{CallEnding, CallNotReached, CentralWorkOutcome, CentralWorkPort};

const SCHEDULE_COMMAND_BUDGET: Duration = Duration::from_secs(25);

pub struct ScheduleCoordinator {
    link: CentralWorkPort,
    proof_provider: Arc<dyn LocalSessionProofProvider>,
    clock: Arc<dyn RuntimeClock>,
}

fn schedule_deadline(clock: &dyn RuntimeClock) -> router_clock::ClockInstant {
    clock.monotonic_now().after(SCHEDULE_COMMAND_BUDGET)
}

impl ScheduleCoordinator {
    #[must_use]
    pub fn new(
        link: CentralWorkPort,
        proof_provider: Arc<dyn LocalSessionProofProvider>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            link,
            proof_provider,
            clock,
        }
    }
}

impl ScheduleCoordinationPort for ScheduleCoordinator {
    fn check_available(&self) -> Result<(), ScheduleToolRefusal> {
        self.link
            .is_connected()
            .then_some(())
            .ok_or(ScheduleToolRefusal::NoCentralLink)
    }

    fn run<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        operation: ScheduleOperation,
    ) -> ScheduleOperationFuture<'call, ScheduleAnswer> {
        Box::pin(async move {
            let deadline = schedule_deadline(self.clock.as_ref());
            let proof = router_clock::timeout_at(
                self.clock.as_ref(),
                deadline,
                self.proof_provider.proof_for(caller),
            )
            .await
            .map_err(|_| ScheduleToolRefusal::TransportUnavailable)?
            .map_err(schedule_proof_refusal)?
            .ok_or(ScheduleToolRefusal::SessionNotAdmitted)?;
            let lost = LostAnswer::of(&operation);
            let call = ScheduleSessionCall {
                session_id: proof.central_session_id,
                secret: proof.secret,
                input: operation,
            };
            let reply = self
                .link
                .call::<ScheduleCommandRpc>(proof.organization_id, call, deadline)
                .await;
            match schedule_reply(reply, lost)? {
                ScheduleResult::Answered(answer) => Ok(answer),
                ScheduleResult::Failed(error) => {
                    Err(ScheduleToolRefusal::Operation(Box::new(error)))
                }
            }
        })
    }
}

fn schedule_reply(
    outcome: CentralWorkOutcome<workspace_model::s4b_schedule_wire::ScheduleCommandReply>,
    lost: LostAnswer,
) -> Result<ScheduleResult, ScheduleToolRefusal> {
    use ScheduleToolRefusal as Refusal;
    if let CentralWorkOutcome::AnswerLost(ending) = &outcome {
        tracing::warn!(ending = ?ending, lost = ?lost, "Central schedule answer lost");
    }
    match outcome {
        CentralWorkOutcome::NotReached(CallNotReached::WaitLineDeadline) => {
            Err(Refusal::WaitLineDeadline)
        }
        CentralWorkOutcome::RefusedByLink(reason)
            if reason.status == crate::CentralWorkRefusalStatus::LinkChanged =>
        {
            Err(Refusal::LinkChanged)
        }
        CentralWorkOutcome::RefusedByLink(reason)
            if reason.status == crate::CentralWorkRefusalStatus::RunRetired =>
        {
            Err(Refusal::RunRetired)
        }
        CentralWorkOutcome::Answered(reply) => Ok(reply.result),
        CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::SessionProofNotAccepted | LinkCallRefusal::AuthorityLapsed { .. },
        )
        | CentralWorkOutcome::RefusedByLink(_) => Err(Refusal::NoCentralLink),
        CentralWorkOutcome::NotReached(CallNotReached::LaneFull) => Err(Refusal::CentralBusy),
        CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame)
        | CentralWorkOutcome::AnswerLost(CallEnding::InvalidFrame) => Err(Refusal::UnexpectedReply),
        CentralWorkOutcome::NotReached(CallNotReached::Ended(_))
        | CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::UnknownCall
            | LinkCallRefusal::WrongTarget
            | LinkCallRefusal::NotPermitted
            | LinkCallRefusal::CentralFault,
        ) => Err(Refusal::TransportUnavailable),
        CentralWorkOutcome::AnswerLost(
            CallEnding::Deadline
            | CallEnding::WriterWindowElapsed
            | CallEnding::CarrierClosed(_)
            | CallEnding::TransportLost
            | CallEnding::EnrollmentEnded(_)
            | CallEnding::DeliveryConsumerStalled
            | CallEnding::SettingsChanged
            | CallEnding::Shutdown
            | CallEnding::DriverDropped
            | CallEnding::CallerCancelled,
        ) => Err(Refusal::AnswerLost(lost)),
    }
}

/// A proof lookup that could not answer. A retiring proof owner or a down link is
/// retryable and never a verdict on the caller.
fn schedule_proof_refusal(refusal: WakeToolRefusal) -> ScheduleToolRefusal {
    if matches!(refusal, WakeToolRefusal::NoCentralLink) {
        ScheduleToolRefusal::NoCentralLink
    } else {
        ScheduleToolRefusal::TransportUnavailable
    }
}

#[cfg(test)]
#[path = "schedule_tool_port_test.rs"]
mod tests;
