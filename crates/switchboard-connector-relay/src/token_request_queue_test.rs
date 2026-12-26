use super::*;
use router_clock::ManualClock;

#[tokio::test]
async fn a_caller_that_leaves_the_queue_takes_no_place() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let queue = Arc::new(TokenRequestQueue::new(clock.clone()));
    for _ in 0..REQUESTS_PER_WINDOW {
        queue.turn().await;
    }
    let leaving = tokio::spawn({
        let queue = queue.clone();
        async move { queue.turn().await }
    });
    tokio::task::yield_now().await;
    assert!(!leaving.is_finished());
    leaving.abort();
    let _ = leaving.await;

    clock.advance(WINDOW).unwrap();
    for _ in 0..REQUESTS_PER_WINDOW {
        queue.turn().await;
    }
    assert_eq!(queue.starts.lock().await.len(), REQUESTS_PER_WINDOW);
}
