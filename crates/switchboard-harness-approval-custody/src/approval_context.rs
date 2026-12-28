//! Active per-turn approval context shared across the provider request handlers and turn cancellation.

use std::{future::Future, sync::Arc};

use session_event_model::{ApprovalRequest, QuestionRequest, QuestionResponse};
use switchboard_harness_contracts::ApprovalPortOutcome;
use switchboard_harness_contracts::{
    ApprovalContext, Decision, ExactScope, ExactTurn, RequestCancellation, RequestDecisionRefusal,
    TransportRun,
};
use tokio_util::sync::CancellationToken;

use crate::{
    HarnessRequestPayloads, HarnessRequestPolicy,
    approval_response_barrier::{PermissionResponseBarrier, PermissionResponseGuard, PolicyStop},
    observe_cancellation,
};

pub struct ActiveApprovalContext<P: HarnessRequestPayloads> {
    pub approval: Arc<P::Context>,
    pub operation_id: Arc<P::OperationId>,
    pub generation: switchboard_harness_contracts::SessionGeneration,
    pub incarnation: switchboard_harness_contracts::OwnerIncarnation,
    pub turn: Option<switchboard_harness_contracts::TurnId>,
    pub cancelling: CancellationToken,
    pub responses: Arc<PermissionResponseBarrier>,
    pub(crate) stop: Arc<PolicyStop>,
}

impl<P: HarnessRequestPayloads> Clone for ActiveApprovalContext<P> {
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

impl<P: HarnessRequestPayloads> ActiveApprovalContext<P> {
    pub fn exact_turn(&self) -> Option<ExactTurn> {
        Some(ExactTurn {
            run: TransportRun {
                incarnation: self.incarnation,
                generation: self.generation,
            },
            turn: self.turn?,
        })
    }

    pub fn track_peer_response(
        &self,
        method: &'static str,
        id: String,
        peer: Arc<dyn switchboard_harness_contracts::RequestCancellationSignal>,
    ) -> Option<PermissionResponseGuard> {
        self.responses
            .track(method, id, peer, self.cancelling.clone())
    }

    pub fn managed_refusal(
        &self,
        policy: &HarnessRequestPolicy<P>,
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

    pub async fn decide_approval(
        &self,
        policy: &HarnessRequestPolicy<P>,
        request: ApprovalRequest,
        peer: Arc<dyn switchboard_harness_contracts::RequestCancellationSignal>,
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

    pub async fn decide_question(
        &self,
        policy: &HarnessRequestPolicy<P>,
        request: QuestionRequest,
        peer: Arc<dyn switchboard_harness_contracts::RequestCancellationSignal>,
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
        peer: Arc<dyn switchboard_harness_contracts::RequestCancellationSignal>,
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
            // Even a standing policy answer leaves the provider owing this new wire
            // request a response. Decline it without touching that answer.
            Decision::Refused(
                RequestDecisionRefusal::AlreadyAnswered
                | RequestDecisionRefusal::AnsweredElsewhere
                | RequestDecisionRefusal::NoOpenScope
                | RequestDecisionRefusal::ScopeEnded,
            ) => None,
        }
    }

    pub async fn cancel_after_refusal(
        self,
        request_policy: Arc<HarnessRequestPolicy<P>>,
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
