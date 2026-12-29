use super::*;

#[tokio::test]
async fn busy_socket_retains_both_topics_and_resubscription_resets_the_baseline() {
    let (tx, mut rx) = watch::channel([0; 2]);
    let mut seen = *rx.borrow_and_update();
    let both = LiveTopic::ALL.into_iter().collect();
    for topic in LiveTopic::ALL {
        publish(&tx, [topic].into_iter().collect());
    }
    rx.changed().await.unwrap();
    assert_eq!(
        unseen(both, &mut seen, *rx.borrow_and_update()),
        LiveTopic::ALL
    );
    publish(&tx, both);
    seen = *rx.borrow_and_update();
    assert!(unseen(both, &mut seen, *rx.borrow_and_update()).is_empty());
}
