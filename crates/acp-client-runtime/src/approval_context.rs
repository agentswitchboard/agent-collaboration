//! Active per-turn approval context shared across ACP request handlers and turn cancellation.

use std::{future::Future, sync::Arc};

use session_event_model::{ApprovalRequest, QuestionRequest, QuestionResponse};
use switchboard_harness_contracts::{
    ApprovalContext, Decision, ExactScope, ExactTurn, RequestCancellation, RequestDecisionRefusal,
};
use tokio_util::sync::CancellationToken;

use crate::{
    AcpRequestPayloads, AcpRequestPolicy, ApprovalPortOutcome,
    acp_transport::TransportRun,
    approval_response_barrier::{PermissionResponseBarrier, PermissionResponseGuard, PolicyStop},
    interaction_port::observe_cancellation,
};

pub(crate) struct ActiveApprovalContext<P: AcpRequestPayloads> {
    pub(crate) approval: Arc<P::Context>,
    pub(crate) operation_id: Arc<P::OperationId>,
    pub(crate) generation: provider_session_machines::SessionGeneration,
    pub(crate) incarnation: provider_session_machines::session_owner::OwnerIncarnation,
    pub(crate) turn: Option<provider_session_machines::session_turn_machine::TurnId>,
    pub(crate) cancelling: CancellationToken,
    pub(crate) responses: Arc<PermissionResponseBarrier>,
    pub(crate) stop: Arc<PolicyStop>,
}

impl<P: AcpRequestPayloads> Clone for ActiveApprovalContext<P> {
    fn clone(&self) -> Self {
        Self {
            approval: self.approval.clone(),
            operation_id: self.operation_id.clone(),
            generation: self.generation,
            incarnation: self.incarnation,
            turn: self.turn,
            cancelling: self.cancelling.clone(),
            responses: Arc::clone(&self.responses),
            stop: Arc::clone(&self.stop),
        }
    }
}

impl<P: AcpRequestPayloads> ActiveApprovalContext<P> {
    pub(crate) fn exact_turn(&self) -> Option<ExactTurn> {
        Some(ExactTurn {
            run: TransportRun {
                incarnation: self.incarnation,
                generation: self.generation,
            },
            turn: self.turn?,
        })
    }

    pub(crate) fn track_response(
        &self,
        method: &'static str,
        id: &impl serde::Serialize,
        peer: agent_client_protocol::RequestCancellation,
    ) -> Option<PermissionResponseGuard> {
        self.responses
            .track(method, id, peer, self.cancelling.clone())
    }

    pub(crate) fn managed_refusal(
        &self,
        policy: &AcpRequestPolicy<P>,
    ) -> Option<session_event_model::managed_interaction_refusal::ManagedInteractionRefusal> {
        self.responses
            .is_open()
            .then(|| policy.managed_refusal())
            .flatten()
    }

    fn policy_context(&self) -> ApprovalContext<P::Context> {
        let run = TransportRun {
            incarnation: self.incarnation,
            generation: self.generation,
        };
        ApprovalContext {
            scope: match self.turn {
                Some(turn) => ExactScope::Turn(ExactTurn { run, turn }),
                None => ExactScope::Session { run },
            },
            context: self.approval.as_ref().clone(),
        }
    }

    fn policy_cancellation(&self, request: CancellationToken) -> RequestCancellation {
        RequestCancellation {
            turn: observe_cancellation(self.cancelling.clone()),
            request: observe_cancellation(request),
        }
    }

    pub(crate) async fn decide_approval(
        &self,
        policy: &AcpRequestPolicy<P>,
        request: ApprovalRequest,
        peer: agent_client_protocol::RequestCancellation,
    ) -> ApprovalPortOutcome {
        let cancellation = CancellationToken::new();
        if !self.responses.is_open() {
            return ApprovalPortOutcome::Cancelled;
        }
        let decision = policy.decide_approval(
            self.policy_context(),
            request,
            self.policy_cancellation(cancellation.clone()),
        );
        self.wait_for_decision(decision, peer, cancellation)
            .await
            .unwrap_or(ApprovalPortOutcome::Cancelled)
    }

    pub(crate) async fn decide_question(
        &self,
        policy: &AcpRequestPolicy<P>,
        request: QuestionRequest,
        peer: agent_client_protocol::RequestCancellation,
    ) -> QuestionResponse {
        let cancellation = CancellationToken::new();
        if !self.responses.is_open() {
            return QuestionResponse::Cancelled;
        }
        let decision = policy.decide_question(
            self.policy_context(),
            request,
            self.policy_cancellation(cancellation.clone()),
        );
        self.wait_for_decision(decision, peer, cancellation)
            .await
            .unwrap_or(QuestionResponse::Cancelled)
    }

    async fn wait_for_decision<Answer>(
        &self,
        decision: impl Future<Output = Decision<Answer>>,
        peer: agent_client_protocol::RequestCancellation,
        request: CancellationToken,
    ) -> Option<Answer> {
        let scope_stopped = async {
            self.responses.ended().await;
            self.stop.finished.cancelled().await;
        };
        tokio::pin!(decision, scope_stopped);
        let decision = tokio::select! {
            biased;
            () = peer.cancelled() => {
                request.cancel();
                tokio::select! {
                    biased;
                    _ = &mut decision => {}
                    () = &mut scope_stopped => {}
                }
                return None;
            }
            decision = &mut decision => decision,
            () = &mut scope_stopped => return None,
        };
        match decision {
            Decision::Answer(answer) => Some(answer),
            // Even a standing policy answer leaves ACP owing this new wire
            // request a response. Decline it without touching that answer.
            Decision::Refused(
                RequestDecisionRefusal::AlreadyAnswered
                | RequestDecisionRefusal::AnsweredElsewhere
                | RequestDecisionRefusal::NoOpenScope
                | RequestDecisionRefusal::ScopeEnded,
            ) => None,
        }
    }

    pub(crate) async fn cancel_after_refusal(
        self,
        request_policy: Arc<AcpRequestPolicy<P>>,
        refusal: session_event_model::managed_interaction_refusal::ManagedInteractionRefusal,
    ) {
        tracing::warn!(
            reason_code = refusal.code(),
            reason = refusal.reason(),
            "managed provider interaction refused"
        );
        request_policy
            .cancel_after_managed_refusal(self.policy_context())
            .await;
    }
}
