use super::{
    ConversationClientError, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationResult,
    ConversationOperationSettlement, ConversationOperationWaitOutput, ConversationSettlement,
    ConversationSettlementDetail, ConversationStopReason, NonEmptyText, OperationId,
    ProviderLoadOutput, ProviderOperationEffect, ProviderOperationStage, ProviderPromptOutput,
    ProviderPromptStopReason, SessionRef,
};
#[derive(Clone, Copy)]
pub(crate) enum ProviderSettlementKind {
    Load,
    Prompt,
}

pub(crate) fn provider_operation_result(
    waited: collaboration_protocol::ConversationOperationWaitResult,
    operation_id: OperationId,
    target: SessionRef,
    expected: ProviderSettlementKind,
) -> Result<ConversationOperationResult, ConversationClientError> {
    let settlement = match (expected, waited.output) {
        (
            ProviderSettlementKind::Load,
            ConversationOperationWaitOutput::Available {
                settlement:
                    ConversationOperationSettlement::Loaded {
                        target: settled_target,
                        effective_settings,
                    },
            },
        ) if settled_target == target => Some(ConversationSettlement {
            target: settled_target,
            stop_reason: None,
            detail: ConversationSettlementDetail::ProviderLoad {
                output: ProviderLoadOutput::Available { effective_settings },
            },
        }),
        (
            ProviderSettlementKind::Prompt,
            ConversationOperationWaitOutput::Available {
                settlement:
                    ConversationOperationSettlement::PromptCompleted {
                        target: settled_target,
                        stop_reason,
                        response,
                    },
            },
        ) if settled_target == target => Some(ConversationSettlement {
            target: settled_target,
            stop_reason: Some(provider_stop_reason(stop_reason)),
            detail: ConversationSettlementDetail::ProviderPrompt {
                output: ProviderPromptOutput::Available { text: response },
            },
        }),
        (
            ProviderSettlementKind::Load,
            ConversationOperationWaitOutput::OutputUnavailable { reason },
        ) if waited.operation.stage == ProviderOperationStage::Terminal
            && waited.operation.effect == ProviderOperationEffect::Applied
            && waited.operation.target.as_ref() == Some(&target) =>
        {
            Some(ConversationSettlement {
                target: target.clone(),
                stop_reason: None,
                detail: ConversationSettlementDetail::ProviderLoad {
                    output: ProviderLoadOutput::Unavailable { reason },
                },
            })
        }
        (
            ProviderSettlementKind::Prompt,
            ConversationOperationWaitOutput::OutputUnavailable { reason },
        ) if waited.operation.stage == ProviderOperationStage::Terminal
            && waited.operation.effect == ProviderOperationEffect::Applied
            && waited.operation.target.as_ref() == Some(&target) =>
        {
            Some(ConversationSettlement {
                target: target.clone(),
                stop_reason: None,
                detail: ConversationSettlementDetail::ProviderPrompt {
                    output: ProviderPromptOutput::Unavailable { reason },
                },
            })
        }
        (
            ProviderSettlementKind::Prompt,
            ConversationOperationWaitOutput::Available {
                settlement:
                    ConversationOperationSettlement::Steered {
                        target: settled_target,
                        turn_approver,
                    },
            },
        ) if settled_target == target => Some(ConversationSettlement {
            target: settled_target,
            stop_reason: None,
            detail: ConversationSettlementDetail::ProviderSteered { turn_approver },
        }),
        (
            ProviderSettlementKind::Prompt,
            ConversationOperationWaitOutput::Available {
                settlement:
                    ConversationOperationSettlement::SteerStartedTurn {
                        target: settled_target,
                        turn_id,
                    },
            },
        ) if settled_target == target => Some(ConversationSettlement {
            target: settled_target,
            stop_reason: None,
            detail: ConversationSettlementDetail::ProviderSteerStartedTurn { turn_id },
        }),
        (_, ConversationOperationWaitOutput::Pending) => None,
        _ => {
            return Err(operation_settlement_failure(
                operation_id,
                target,
                waited.operation.effect,
            ));
        }
    };
    if let Some(settlement) = settlement {
        return Ok(ConversationOperationResult::Completed {
            target,
            operation_id: Some(operation_id),
            settlement,
        });
    }
    if waited.operation.stage == ProviderOperationStage::Terminal {
        return Err(operation_settlement_failure(
            operation_id,
            target,
            waited.operation.effect,
        ));
    }
    // Still waiting in the session's line, not running: say queued (D1 R12).
    if matches!(
        waited.operation.queue_state,
        Some(collaboration_protocol::ConversationOperationQueueState::RouterQueued)
    ) {
        return Ok(ConversationOperationResult::queued(operation_id, target));
    }
    Ok(ConversationOperationResult::Pending {
        operation_id,
        target,
    })
}

/// The operation is waiting in its session's line, not running.
pub(super) fn router_queued(
    snapshot: &collaboration_protocol::ConversationOperationSnapshot,
) -> bool {
    matches!(
        snapshot.queue_state,
        Some(collaboration_protocol::ConversationOperationQueueState::RouterQueued)
    )
}

pub(super) fn provider_stop_reason(reason: ProviderPromptStopReason) -> ConversationStopReason {
    match reason {
        ProviderPromptStopReason::EndTurn => ConversationStopReason::EndTurn,
        ProviderPromptStopReason::MaxTokens => ConversationStopReason::MaxTokens,
        ProviderPromptStopReason::MaxTurnRequests => ConversationStopReason::MaxTurnRequests,
        ProviderPromptStopReason::Refusal => ConversationStopReason::Refusal,
        ProviderPromptStopReason::Cancelled => ConversationStopReason::Cancelled,
        ProviderPromptStopReason::Unknown(value) => ConversationStopReason::Unknown(value),
    }
}

fn operation_settlement_failure(
    operation_id: OperationId,
    target: SessionRef,
    effect: ProviderOperationEffect,
) -> ConversationClientError {
    let message = match NonEmptyText::try_from(
        "conversation operation ended without its expected settlement; inspect the operation ID"
            .to_owned(),
    ) {
        Ok(message) => message,
        Err(_) => {
            return ConversationClientError::InvalidInput(
                "invalid static settlement failure message",
            );
        }
    };
    ConversationClientError::OperationFailure(Box::new(ConversationOperationFailure {
        kind: if effect == ProviderOperationEffect::Unknown {
            ConversationOperationFailureKind::OutcomeUnknown
        } else {
            ConversationOperationFailureKind::ProviderRejected
        },
        stage: ConversationOperationFailureStage::Settlement,
        effect,
        message,
        operation_id: Some(operation_id),
        invalid_setting: None,
        provider_code: None,
        target: Some(target),
        endpoint: None,
        availability: None,
    }))
}

#[cfg(test)]
#[path = "provider_prompt_result_test.rs"]
mod provider_prompt_result_test;
