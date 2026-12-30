use super::{Method, Outbound, Writer};
use router_clock::ManualClock;
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn ordinary_call_keeps_its_reply_after_sixty_seconds_of_backpressure() {
    let clock = Arc::new(ManualClock::new("2026-01-01T00:00:00Z".parse().unwrap()));
    let (writer, mut requests) = Writer::test_channel(clock.clone());
    let call = writer.call(Method::Open, json!({"kind": "load", "cwd": "/work"}));
    tokio::pin!(call);
    assert!(futures_util::poll!(&mut call).is_pending());
    let Outbound(request, reply) = requests.try_recv().unwrap();
    assert!(matches!(request.method, Method::Open));

    clock.advance(Duration::from_secs(60)).unwrap();
    assert!(futures_util::poll!(&mut call).is_pending());
    let opened = json!({"sessionId": "restored"});
    reply.send(Ok(opened.clone())).unwrap();
    assert_eq!(call.await.unwrap(), opened);
}

#[tokio::test]
async fn side_question_deadline_comes_from_the_explicit_budget() {
    let clock = Arc::new(ManualClock::new("2026-01-01T00:00:00Z".parse().unwrap()));
    let (writer, mut requests) = Writer::test_channel(clock.clone());
    let call = writer.call_with_timeout(
        Method::SideQuestion,
        json!({"parentSessionId": "parent", "question": "status", "cwd": "/work"}),
        Duration::from_secs(45),
    );
    tokio::pin!(call);
    assert!(futures_util::poll!(&mut call).is_pending());
    let Outbound(request, _reply) = requests.try_recv().unwrap();
    assert!(matches!(request.method, Method::SideQuestion));

    clock.advance(Duration::from_secs(44)).unwrap();
    assert!(futures_util::poll!(&mut call).is_pending());
    clock.advance(Duration::from_secs(1)).unwrap();
    assert!(matches!(
        futures_util::poll!(&mut call),
        std::task::Poll::Ready(Err(super::BridgeError::OutcomeUnknown(_)))
    ));
}
