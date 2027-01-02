//! Shared-server broadcasts must leave the decision to the socket owning the target.
use super::{
    fixture::id,
    wire_fixture::{Rig, active, command, completion, thread},
};
use serde_json::json;
use switchboard_harness_contracts::{DispatchResult, WireOutcome, WorkReply};

#[tokio::test]
async fn live_turn_ignores_foreign_and_server_wide_requests_before_validating_them() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let prompt = rig.offer(1, false);
    peer.answer("turn/start", json!({"turn":active()})).await;

    // Even a matching turn id cannot authorize a frame for a sub-agent.
    let mut foreign = command();
    foreign["params"]["threadId"] = json!(id(44));
    peer.send(foreign).await;
    peer.send(json!({"id":1,"method":"account/chatgptAuthTokens/refresh","params":{}}))
        .await;
    peer.send(json!({"id":2,"method":"unknown/request","params":{"threadId":id(44)}}))
        .await;
    // The owned marker must be the very next frame, with no denial or error before it.
    peer.fence().await;
    assert!(rig.admitted.try_recv().is_err());

    peer.send(command()).await;
    let ask = rig.admitted.recv().await.unwrap();
    rig.approve(ask.waiting_request().clone());
    assert_eq!(
        peer.receive().await,
        json!({"id":0,"result":{"decision":"accept"}})
    );
    peer.send(
        json!({"method":"serverRequest/resolved","params":{"threadId":thread(),"requestId":0}}),
    )
    .await;
    peer.send(completion()).await;
    assert!(matches!(
        prompt.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
    rig.finish().await;
}

#[tokio::test]
async fn buffered_broadcasts_cannot_consume_the_threads_callback_capacity() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let prompt = rig.offer(1, false);
    let start = peer.read("turn/start").await;
    // Exceed the control frame bound before the turn/start reply is released.
    for seq in 1..=513 {
        peer.send(json!({"id":seq,"method":"account/chatgptAuthTokens/refresh","params":{}}))
            .await;
    }
    peer.send(json!({"id":start["id"],"result":{"turn":active()}}))
        .await;
    peer.fence().await;
    assert!(rig.admitted.try_recv().is_err());
    peer.send(completion()).await;
    assert!(matches!(
        prompt.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
    rig.finish().await;
}
