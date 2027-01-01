use super::*;

#[tokio::test]
async fn busy_socket_retains_all_topics_filters_subset_and_resubscription_resets_baseline() {
    let (tx, mut rx) = watch::channel([0; LiveTopic::ALL.len()]);
    let mut seen = *rx.borrow_and_update();
    let mut subset_seen = seen;
    let all = LiveTopic::ALL.into_iter().collect();
    let subset: LiveTopicSet = [LiveTopic::Boards, LiveTopic::Workspaces]
        .into_iter()
        .collect();
    for topic in LiveTopic::ALL {
        publish(&tx, [topic].into_iter().collect());
    }
    rx.changed().await.unwrap();
    let current = *rx.borrow_and_update();
    assert_eq!(unseen(all, &mut seen, current), LiveTopic::ALL);
    assert_eq!(
        unseen(subset, &mut subset_seen, current),
        [LiveTopic::Boards, LiveTopic::Workspaces]
    );
    publish(&tx, all);
    seen = *rx.borrow_and_update();
    assert!(unseen(all, &mut seen, *rx.borrow_and_update()).is_empty());
}
