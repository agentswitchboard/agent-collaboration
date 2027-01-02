use super::{
    CancellationToken, InputId, SessionRef, SupervisorWarmPromptSubmitter, WarmModelFence,
    WarmPromptRefusalReason, WarmPromptSubmitter, WarmRun, Weak,
};
use provider_session_machines::{
    SessionGeneration,
    session_owner::{ConnectionEpoch, OwnerAddress, OwnerIncarnation},
};
#[tokio::test]
async fn cancellation_is_distinct_from_a_retired_supervisor() {
    let submitter = SupervisorWarmPromptSubmitter {
        gate: None,
        helper_turn_notifier: None,
        supervisor: Weak::new(),
        store: Weak::new(),
    };
    let id = uuid::Uuid::from_u128(0x0000_0000_0000_7000_8000_0000_0000_d911);
    let run = WarmRun {
        owner_seq: 1,
        owner: OwnerAddress {
            incarnation: OwnerIncarnation(id),
            connection_epoch: ConnectionEpoch(id),
        },
        generation: SessionGeneration::UNTRACKED,
    };
    let target:SessionRef=serde_json::from_value(serde_json::json!({"endpoint":{"serviceId":"019f0000-0000-7000-8000-00000000d910","endpointId":"claude-local"},"sessionId":"sample"})).unwrap();
    let token = CancellationToken::new();
    for expected in [
        WarmPromptRefusalReason::SupervisorUnavailable,
        WarmPromptRefusalReason::FenceCancelled,
    ] {
        assert_eq!(
            submitter
                .submit_warm_prompt(
                    target.clone(),
                    run,
                    0,
                    InputId::generate(),
                    token.clone(),
                    WarmModelFence::AnyModel
                )
                .await,
            Err(expected)
        );
        token.cancel();
    }
}

#[test]
fn only_proven_non_delivery_refunds_a_reservation() {
    use super::{InputAcceptance, definitively_unsent};
    use collaboration_protocol::ProviderOperationEffect;
    assert!(definitively_unsent(Ok(&InputAcceptance::Unsent {
        reason: None
    })));
    assert!(definitively_unsent(Err(ProviderOperationEffect::None)));
    for receipt in [
        InputAcceptance::Started,
        InputAcceptance::Unknown,
        InputAcceptance::ProviderStarted,
        InputAcceptance::Steered {
            joined_operation: None,
        },
        InputAcceptance::Queued,
        InputAcceptance::QueuePlanChanged,
    ] {
        assert!(!definitively_unsent(Ok(&receipt)));
    }
    for effect in [
        ProviderOperationEffect::Applied,
        ProviderOperationEffect::Unknown,
    ] {
        assert!(!definitively_unsent(Err(effect)));
    }
}
