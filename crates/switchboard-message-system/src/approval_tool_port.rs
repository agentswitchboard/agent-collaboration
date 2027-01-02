#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Executes the parent-session approval tools over the enrolled Mac's work link
//! (`approvals/DEL-15`, M2). The caller already passed the Hop 1 gate and local admission;
//! this unit finds that session's Central proof, sends the call with it, and returns Central's
//! typed outcome unchanged. Without a local proof nothing is sent. A write whose answer is
//! lost names the operation id it left with, so a repeat is answered once from Central's log.

use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

use central_link_protocol::{
    LinkCallRefusal,
    approval_rpc::{
        ApprovalServiceTarget, DecideApprovalAsSessionRpc, ListApprovalsForSessionRpc,
        PassOnApprovalForSessionRpc, ReadApprovalForSessionRpc,
    },
};
use router_clock::{ClockInstant, RuntimeClock};
use switchboard_coordination_ports::approval_tools::{
    AdmittedLocalSession, ApprovalCoordinationPort, ApprovalDecideCall, ApprovalLostAnswer,
    ApprovalOperationFuture, ApprovalPassOnCall, ApprovalRequestId, ApprovalSessionCall,
    ApprovalToolRefusal, DecideApprovalAsSessionReply, DecideApprovalAsSessionRequest,
    ListApprovalsForSessionReply, ListApprovalsForSessionRequest, PassOnApprovalReply,
    PassOnApprovalRequest, ReadApprovalForSessionReply, ReadApprovalForSessionRequest,
};

use crate::wake_tool_port::{
    LocalSessionCentralProof, LocalSessionProofProvider, OrganizationId, SessionSecret,
    WakeToolRefusal,
};
use crate::{CallEnding, CallNotReached, CentralWorkOutcome, CentralWorkPort};

const APPROVAL_CALL_BUDGET: Duration = Duration::from_secs(30);

type WorkCall<'call, Reply> =
    Pin<Box<dyn Future<Output = CentralWorkOutcome<Reply>> + Send + 'call>>;

/// The four parent-session calls this unit makes; the work port in production, a script in
/// tests.
pub(crate) trait ApprovalWorkLink: Send + Sync {
    fn is_connected(&self) -> bool;
    fn list(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, ListApprovalsForSessionRequest>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, ListApprovalsForSessionReply>;
    fn read(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, ReadApprovalForSessionRequest>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, ReadApprovalForSessionReply>;
    fn decide(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, DecideApprovalAsSessionRequest>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, DecideApprovalAsSessionReply>;
    fn pass_on(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, PassOnApprovalRequest>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, PassOnApprovalReply>;
}

impl ApprovalWorkLink for CentralWorkPort {
    fn is_connected(&self) -> bool {
        self.is_connected()
    }

    fn list(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, ListApprovalsForSessionRequest>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, ListApprovalsForSessionReply> {
        Box::pin(self.call::<ListApprovalsForSessionRpc>(target, call, deadline))
    }

    fn read(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, ReadApprovalForSessionRequest>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, ReadApprovalForSessionReply> {
        Box::pin(self.call::<ReadApprovalForSessionRpc>(target, call, deadline))
    }

    fn decide(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, DecideApprovalAsSessionRequest>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, DecideApprovalAsSessionReply> {
        Box::pin(self.call::<DecideApprovalAsSessionRpc>(target, call, deadline))
    }

    fn pass_on(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, PassOnApprovalRequest>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, PassOnApprovalReply> {
        Box::pin(self.call::<PassOnApprovalForSessionRpc>(target, call, deadline))
    }
}

/// One per Router: it holds no state of its own between calls.
pub struct ApprovalCoordinator {
    fallback_nudge: Option<Arc<dyn switchboard_message_custody::fallback_nudge::FallbackNudgePort>>,
    link: Box<dyn ApprovalWorkLink>,
    proof_provider: Arc<dyn LocalSessionProofProvider>,
    clock: Arc<dyn RuntimeClock>,
}

impl ApprovalCoordinator {
    #[must_use]
    pub fn new(
        link: CentralWorkPort,
        proof_provider: Arc<dyn LocalSessionProofProvider>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self::with_link(Box::new(link), proof_provider, clock)
    }

    pub(crate) fn with_link(
        link: Box<dyn ApprovalWorkLink>,
        proof_provider: Arc<dyn LocalSessionProofProvider>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            fallback_nudge: None,
            link,
            proof_provider,
            clock,
        }
    }

    #[must_use]
    pub fn with_fallback_nudge(
        mut self,
        port: Option<Arc<dyn switchboard_message_custody::fallback_nudge::FallbackNudgePort>>,
    ) -> Self {
        self.fallback_nudge = port;
        self
    }

    fn observed(&self, caller: &AdmittedLocalSession, ids: &[ApprovalRequestId]) {
        if let Some(port) = &self.fallback_nudge {
            port.notify_approvals_observed(caller.address(), ids);
        }
    }

    /// Stage 2: the caller's own Central proof from `credentials.sqlite`, or a refusal made
    /// before anything leaves this Mac.
    async fn required_proof(
        &self,
        caller: &AdmittedLocalSession,
    ) -> Result<LocalSessionCentralProof, ApprovalToolRefusal> {
        self.proof_provider
            .proof_for(caller)
            .await
            .map_err(proof_lookup_refusal)?
            .ok_or(ApprovalToolRefusal::SessionNotAdmitted)
    }

    fn deadline(&self) -> ClockInstant {
        self.clock.monotonic_now().after(APPROVAL_CALL_BUDGET)
    }
}

/// Splits a proof into the call's target and its sealed session call.
fn session_call<Input>(
    proof: LocalSessionCentralProof,
    input: Input,
) -> (
    ApprovalServiceTarget,
    ApprovalSessionCall<SessionSecret, Input>,
) {
    let LocalSessionCentralProof {
        organization_id,
        central_session_id,
        secret,
    } = proof;
    (
        service_target(organization_id),
        ApprovalSessionCall {
            session_id: central_session_id,
            secret,
            input,
        },
    )
}

const fn service_target(organization_id: OrganizationId) -> ApprovalServiceTarget {
    ApprovalServiceTarget { organization_id }
}

impl ApprovalCoordinationPort for ApprovalCoordinator {
    fn check_available(&self) -> Result<(), ApprovalToolRefusal> {
        self.link
            .is_connected()
            .then_some(())
            .ok_or(ApprovalToolRefusal::NoCentralLink)
    }

    fn list<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        cursor: Option<ApprovalRequestId>,
    ) -> ApprovalOperationFuture<'call, ListApprovalsForSessionReply> {
        Box::pin(async move {
            let proof = self.required_proof(caller).await?;
            let first_page = cursor.is_none();
            let (target, call) = session_call(proof, ListApprovalsForSessionRequest { cursor });
            let reply = approval_reply(
                self.link.list(target, call, self.deadline()).await,
                ApprovalLostAnswer::Read {},
            )?;
            let ListApprovalsForSessionReply::Page { items, .. } = &reply;
            let ids: Vec<_> = items.iter().map(|item| item.request_id.clone()).collect();
            if (first_page && items.is_empty()) || !ids.is_empty() {
                self.observed(caller, &ids);
            }
            Ok(reply)
        })
    }

    fn read<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        request_id: ApprovalRequestId,
    ) -> ApprovalOperationFuture<'call, ReadApprovalForSessionReply> {
        Box::pin(async move {
            let proof = self.required_proof(caller).await?;
            let (target, call) = session_call(
                proof,
                ReadApprovalForSessionRequest {
                    request_id: request_id.clone(),
                },
            );
            let reply = approval_reply(
                self.link.read(target, call, self.deadline()).await,
                ApprovalLostAnswer::Read {},
            )?;
            if matches!(reply, ReadApprovalForSessionReply::Request { .. }) {
                self.observed(caller, &[request_id]);
            }
            Ok(reply)
        })
    }

    fn decide<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        call: ApprovalDecideCall,
    ) -> ApprovalOperationFuture<'call, DecideApprovalAsSessionReply> {
        Box::pin(async move {
            let proof = self.required_proof(caller).await?;
            let request_id = call.request_id.clone();
            let lost = ApprovalLostAnswer::Write {
                operation_id: call.operation_id.clone(),
            };
            let (target, call) = session_call(proof, call.into_wire());
            let reply =
                approval_reply(self.link.decide(target, call, self.deadline()).await, lost)?;
            if matches!(
                reply,
                DecideApprovalAsSessionReply::SavedDecision { .. }
                    | DecideApprovalAsSessionReply::AlreadyDecided { .. }
                    | DecideApprovalAsSessionReply::TooLate {}
            ) {
                self.observed(caller, &[request_id]);
            }
            Ok(reply)
        })
    }

    fn pass_on<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        call: ApprovalPassOnCall,
    ) -> ApprovalOperationFuture<'call, PassOnApprovalReply> {
        Box::pin(async move {
            let proof = self.required_proof(caller).await?;
            let request_id = call.request_id.clone();
            let lost = ApprovalLostAnswer::Write {
                operation_id: call.operation_id.clone(),
            };
            let (target, call) = session_call(proof, call.into_wire());
            let reply =
                approval_reply(self.link.pass_on(target, call, self.deadline()).await, lost)?;
            if matches!(
                reply,
                PassOnApprovalReply::PassedOn { .. }
                    | PassOnApprovalReply::PassedOnAndDecided { .. }
                    | PassOnApprovalReply::AlreadyDecided { .. }
                    | PassOnApprovalReply::TooLate {}
            ) {
                self.observed(caller, &[request_id]);
            }
            Ok(reply)
        })
    }
}

/// Stage 3 and the link: Central's answer, its proof refusal, or how the call failed. Every
/// domain outcome is Central's own reply, kept whole.
fn approval_reply<Reply>(
    outcome: CentralWorkOutcome<Reply>,
    lost: ApprovalLostAnswer,
) -> Result<Reply, ApprovalToolRefusal> {
    use ApprovalToolRefusal as Refusal;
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
        CentralWorkOutcome::Answered(reply) => Ok(reply),
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::SessionProofNotAccepted) => {
            Err(Refusal::SessionProofNotAccepted)
        }
        CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::AuthorityLapsed { .. })
        | CentralWorkOutcome::RefusedByLink(_) => Err(Refusal::NoCentralLink),
        CentralWorkOutcome::NotReached(CallNotReached::LaneFull) => Err(Refusal::CentralBusy),
        // Nothing left this Mac: the request itself could not be framed.
        CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame) => {
            Err(Refusal::UnexpectedReply)
        }
        CentralWorkOutcome::NotReached(CallNotReached::Ended(_))
        | CentralWorkOutcome::RefusedByCentral(
            LinkCallRefusal::UnknownCall
            | LinkCallRefusal::WrongTarget
            | LinkCallRefusal::NotPermitted
            | LinkCallRefusal::CentralFault,
        ) => Err(Refusal::TransportUnavailable),
        // Every ending after dispatch, a reply that did not match its call included: Central may
        // have committed, so a write keeps the operation id that recovers it.
        CentralWorkOutcome::AnswerLost(
            CallEnding::InvalidFrame
            | CallEnding::Deadline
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

/// A proof lookup that could not answer. A retiring proof owner or a down link is retryable
/// and never a verdict on the caller.
fn proof_lookup_refusal(refusal: WakeToolRefusal) -> ApprovalToolRefusal {
    if matches!(refusal, WakeToolRefusal::NoCentralLink) {
        ApprovalToolRefusal::NoCentralLink
    } else {
        ApprovalToolRefusal::TransportUnavailable
    }
}

#[cfg(test)]
#[path = "approval_tool_port_test.rs"]
mod tests;
