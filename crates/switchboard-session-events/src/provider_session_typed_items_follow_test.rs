use super::{HubStand, new_session};

#[tokio::test]
async fn preparing_a_live_follow_creates_only_the_requested_history() {
    let stand = HubStand::start().await;
    let session = new_session();
    assert!(stand.hub.live_state(&session).await.is_none());
    let follow = stand
        .hub
        .follow_typed_items_live(session.clone())
        .await
        .unwrap();
    assert!(follow.snapshot.items.is_empty());
    assert_eq!(
        stand.hub.live_state(&session).await,
        Some(session_event_model::SessionState::Unloaded)
    );
    assert!(stand.hub.live_state(&new_session()).await.is_none());
}
