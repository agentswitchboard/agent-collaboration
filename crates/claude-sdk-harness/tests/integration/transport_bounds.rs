use super::{BridgeError, ClaudeSdkClient, Method, client, clock, launch};
use serde_json::json;
use std::{
    future::{Future, poll_fn},
    path::Path,
    task::Poll,
    time::Duration,
};

#[tokio::test]
async fn oversized_open_and_readback_cross_both_pipes_and_leave_the_bridge_live() {
    let bridge = client().await;
    // The fake SDK echoes the requested model in the opening readback.
    let model = "x".repeat(16 * 1024 * 1024 + 1);
    let opened = bridge
        .call(
            Method::Open,
            json!({
                "kind":"create", "cwd":"/work", "model":model
            }),
        )
        .await
        .unwrap();
    let echoed = opened["model"].as_str().unwrap();
    assert_eq!(echoed.len(), model.len());
    assert!(echoed == model);
    let closed = bridge
        .call(Method::Close, json!({"sessionId":opened["sessionId"]}))
        .await
        .unwrap();
    assert_eq!(closed["closed"], true);
    bridge.shutdown().await;
}

#[tokio::test]
async fn stalled_initialize_expires_at_thirty_seconds_after_module_delivery() {
    let clock = clock();
    let mut target = launch();
    target.sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/integration/stalled-sdk.ts");
    let connect = ClaudeSdkClient::connect(&target, clock.clone());
    tokio::pin!(connect);

    // The module write and Initialize probe have separate deadlines. Only
    // advance after the first wait has dropped and the second is being polled.
    poll_fn(|cx| {
        assert!(connect.as_mut().poll(cx).is_pending());
        let waits = clock.wait_registrations_since(0);
        if waits.first().is_none_or(|boot| !boot.dropped) {
            return Poll::Pending;
        }
        let [_, initialize] = waits.as_slice() else {
            panic!("the initialize request must have its own deadline");
        };
        assert!(initialize.first_polled_at.is_some());
        assert!(!initialize.dropped);
        Poll::Ready(())
    })
    .await;
    let tick = Duration::from_nanos(1);
    clock.advance(Duration::from_secs(30) - tick).unwrap();
    assert!(futures_util::poll!(&mut connect).is_pending());
    clock.advance(tick).unwrap();
    assert!(matches!(
        futures_util::poll!(&mut connect),
        Poll::Ready(Err(BridgeError::OutcomeUnknown(_)))
    ));
}
