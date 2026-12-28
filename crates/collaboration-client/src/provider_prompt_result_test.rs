//! What a caller is told when the agent answered its steer by starting a new turn.
use super::{ProviderSettlementKind, provider_operation_result};
use crate::{
    ConversationClientError, ConversationOperationResult, ConversationSettlement,
    ConversationSettlementDetail, ConversationStopReason, ProviderPromptOutput,
};
use collaboration_protocol::{
    ConversationOperationWaitResult, OperationId, ProviderOperationEffect, SessionRef,
};
use serde_json::{Value, json};

const TURN: &str = "019f0000-0000-7000-8000-00000000000a";

fn session(session_id: &str) -> SessionRef {
    serde_json::from_value(json!({
        "endpoint":{"serviceId":"019f0000-0000-7000-8000-000000000001","endpointId":"claude-local"},
        "sessionId":session_id
    }))
    .expect("session")
}

/// A settled prompt operation on `target`, with `settlement` as its answer.
fn settled(
    operation_id: &OperationId,
    target: &SessionRef,
    settlement: &Value,
) -> ConversationOperationWaitResult {
    serde_json::from_value(json!({
        "operation":{
            "operationId":operation_id,"operation":"conversationPrompt",
            "binding":{"kind":"externalProvider","binding":{
                "endpoint":target.endpoint,"bindingId":"fixture-binding",
                "runtime":{"provider":"claudeCode","runtimeName":"fixture"},
                "transport":"stdioAcp",
                "generation":{"serviceEpoch":"019f0000-0000-7000-8000-000000000002","generation":1},
                "capabilities":[{"name":"prompt","status":"supported","evidence":"advertised"}]
            }},
            "target":target,"stage":"terminal","effect":"applied","reconciliation":"confirmed",
            "admittedAt":"2026-12-27T00:00:00Z","terminalAt":"2026-12-27T00:00:01Z"
        },
        "output":{"kind":"available","settlement":settlement}
    }))
    .expect("wait result")
}

fn completed(detail: ConversationSettlementDetail) -> ConversationOperationResult {
    let target = session("steered");
    ConversationOperationResult::Completed {
        target: target.clone(),
        operation_id: Some(OperationId::generate()),
        settlement: ConversationSettlement {
            target,
            stop_reason: None,
            detail,
        },
    }
}

/// Oracle: DESIGN-AND-PLAN §2.3: the caller learns the running turn's ID, and is never told that
/// a prompt completed or failed.
#[test]
fn a_steer_that_started_a_turn_names_that_turn_and_no_ending() {
    // Arrange
    let operation_id = OperationId::generate();
    let target = session("steered");
    let waited = settled(
        &operation_id,
        &target,
        &json!({"kind":"steerStartedTurn","target":target,"turnId":TURN}),
    );

    // Act
    let result =
        provider_operation_result(waited, operation_id, target, ProviderSettlementKind::Prompt)
            .expect("a started turn is an answer, not an error");

    // Assert
    let answer = serde_json::to_value(&result).expect("answer JSON");
    assert_eq!(
        answer["settlement"]["detail"],
        json!({"kind":"providerSteerStartedTurn","turnId":TURN})
    );
    assert!(answer["settlement"]["stopReason"].is_null(), "{answer}");
    assert_eq!(
        result.started_turn_receipt().as_deref(),
        Some(
            "Steer started a new turn (019f0000-0000-7000-8000-00000000000a); the agent is still running. Read its progress and reply with events_observe (items between turnStarted and turnEnded for this turnId)."
        )
    );
}

/// A settlement for another session, or for a load, is not this prompt's answer.
#[test]
fn a_started_turn_of_another_session_or_operation_is_refused() {
    let operation_id = OperationId::generate();
    let target = session("steered");
    for (settled_target, expected) in [
        (session("another"), ProviderSettlementKind::Prompt),
        (target.clone(), ProviderSettlementKind::Load),
    ] {
        let waited = settled(
            &operation_id,
            &target,
            &json!({"kind":"steerStartedTurn","target":settled_target,"turnId":TURN}),
        );

        let refused =
            provider_operation_result(waited, operation_id.clone(), target.clone(), expected);

        match refused {
            Err(ConversationClientError::OperationFailure(failure)) => {
                assert_eq!(failure.effect, ProviderOperationEffect::Applied);
                assert_eq!(failure.operation_id, Some(operation_id.clone()));
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}

/// Only a started turn has the receipt: a joined turn and a finished prompt say nothing of one.
#[test]
fn other_answers_carry_no_started_turn_receipt() {
    let finished = ConversationOperationResult::Completed {
        target: session("steered"),
        operation_id: None,
        settlement: ConversationSettlement {
            target: session("steered"),
            stop_reason: Some(ConversationStopReason::EndTurn),
            detail: ConversationSettlementDetail::ProviderPrompt {
                output: ProviderPromptOutput::Available { text: None },
            },
        },
    };

    for other in [
        completed(ConversationSettlementDetail::ProviderSteered {
            turn_approver: None,
        }),
        finished,
    ] {
        assert_eq!(other.started_turn_receipt(), None, "{other:?}");
    }
}
