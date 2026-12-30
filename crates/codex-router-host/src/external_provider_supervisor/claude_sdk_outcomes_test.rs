use super::*;
use collaboration_protocol::{
    ConversationCancelRequest, ProviderOperationEffect, ProviderPromptStopReason,
};

#[tokio::test]
async fn interrupt_confirms_the_cancel_and_the_queued_prompt_finishes_without_reconciliation() {
    let host = Host::start(false).await;
    let target = host.create().await;
    let board = ProviderIdentity::session_to_board(&target).unwrap();
    let mut items = host.hub.follow_typed_items_live(board).await.unwrap();
    let held = host
        .submit(&target, "hold", MessageDelivery::Auto)
        .await
        .unwrap();
    loop {
        if let TypedItemChange::Placed(item) = items.receiver.recv().await.unwrap()
            && matches!(item.body, ItemBody::Assistant {body:AssistantBody::Message {text},..} if text.text() == "part")
        {
            break;
        }
    }
    let queued = host
        .submit(&target, "queued", MessageDelivery::Queue)
        .await
        .unwrap();
    let cancel = OperationId::generate();
    host.supervisor
        .cancel(ConversationCancelRequest {
            operation_id: cancel.clone(),
            target_operation_id: held.clone(),
            target: target.clone(),
            generation: Some(host.binding.generation.clone()),
            requested_by: host.actor.clone(),
            approver: host.actor.clone(),
        })
        .await
        .unwrap();

    assert!(
        matches!(host.settle(cancel).await.unwrap(), Settlement::CancelRequested { target_operation_id, .. } if target_operation_id == held)
    );
    let result = host.settle(held).await.unwrap();
    assert!(
        matches!(
            result,
            Settlement::PromptCompleted {
                stop_reason: ProviderPromptStopReason::Cancelled,
                ..
            }
        ),
        "{result:?}"
    );
    assert_eq!(host.completed(queued).await, "done");
    host.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn signed_out_turn_preserves_the_selected_model_and_allows_a_later_prompt() {
    let host = Host::start(false).await;
    let target = host.create().await;
    let failed = host
        .submit(&target, "auth failure", MessageDelivery::Auto)
        .await
        .unwrap();
    let failure = host.settle(failed).await.unwrap_err();
    assert_eq!(
        failure.kind,
        ConversationOperationFailureKind::AuthenticationRequired
    );
    assert_eq!(failure.effect, ProviderOperationEffect::None);
    assert_eq!(failure.provider_code, Some(-32001));
    let snapshot = host.supervisor.owner_session_snapshot(&target).unwrap();
    let settings = snapshot.settings_catalogue.unwrap().effective_settings();
    assert_eq!(settings.model.as_deref(), Some("haiku"));
    let next = host
        .submit(&target, "continue", MessageDelivery::Auto)
        .await
        .unwrap();
    assert_eq!(host.completed(next).await, "done");
    host.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn background_agent_does_not_hold_the_next_foreground_prompt() {
    let host = Host::start(false).await;
    let target = host.create().await;
    let first = host
        .submit(&target, "bg-agent", MessageDelivery::Auto)
        .await
        .unwrap();
    assert_eq!(host.completed(first).await, "done");
    // This agent never reports idle until the next prompt runs.
    assert_eq!(
        host.supervisor.owner_session_activity(&target),
        ProviderSessionActivity::Idle
    );
    let second = host
        .submit(&target, "continue", MessageDelivery::Auto)
        .await
        .unwrap();
    assert_eq!(host.completed(second).await, "done");
    host.supervisor.shutdown().await.unwrap();
}
