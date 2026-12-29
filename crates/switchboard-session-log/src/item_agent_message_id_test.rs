use crate::{
    SessionLogEventPayload,
    session_log_test_support::{assistant_message, event, save_commands, store_with_session},
};
#[tokio::test]
async fn saved_message_id_is_scoped_to_the_current_history() {
    let (_folder, mut store, key) = store_with_session("cut").await;
    let item = assistant_message("item-a", 1, "hello");
    let id = item.id.clone();
    let mut saved = event(&store, SessionLogEventPayload::ItemFinished { item });
    saved.context.agent_message_id = Some("msg_cut_1".into());
    save_commands(&mut store, &key, vec![saved]).await;
    assert_eq!(
        store
            .item_agent_message_id(&key, &id)
            .await
            .unwrap()
            .as_deref(),
        Some("msg_cut_1")
    );
    assert_eq!(
        store
            .item_agent_message_id(&key, &"unknown".parse().unwrap())
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .item_agent_message_id(&crate::SessionLogKey::new("other"), &id)
            .await
            .unwrap(),
        None
    );
}
