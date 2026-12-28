//! Payloads shared by harnesses that ask the Router for permission or input.
use crate::{
    ApprovalRequest, QuestionRequest, QuestionResponse,
    managed_interaction_refusal::ManagedInteractionRefusal,
};
use switchboard_harness_contracts::RequestPolicyPayloads;
pub type CanonicalRequestPayloads<Context, OperationId> = (
    Context,
    OperationId,
    ApprovalRequest,
    QuestionRequest,
    QuestionResponse,
    ManagedInteractionRefusal,
);

pub trait HarnessRequestPayloads:
    RequestPolicyPayloads<
        ApprovalRequest = ApprovalRequest,
        QuestionRequest = QuestionRequest,
        QuestionResponse = QuestionResponse,
        ManagedRefusal = ManagedInteractionRefusal,
    > + 'static
{
}

impl<Payloads> HarnessRequestPayloads for Payloads where
    Payloads: RequestPolicyPayloads<
            ApprovalRequest = ApprovalRequest,
            QuestionRequest = QuestionRequest,
            QuestionResponse = QuestionResponse,
            ManagedRefusal = ManagedInteractionRefusal,
        > + 'static
{
}
