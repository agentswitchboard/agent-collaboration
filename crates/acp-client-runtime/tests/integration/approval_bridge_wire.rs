//! Undeclared requests on a live session must reach the method fallback.
use crate::approval_bridge_support::{SESSION, setup_connected_client};
use serde_json::json;

#[tokio::test]
async fn undeclared_extensions_never_cross_to_custody() {
    let mut fixture = setup_connected_client().await;
    let _lease = fixture
        .client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), fixture.run, fixture.turn, 1)
        .expect("lease");
    for (id, method) in [
        "cursor/create_plan",
        "cursor/update_todos",
        "cursor/ask_question",
    ]
    .into_iter()
    .enumerate()
    {
        fixture.peer.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":{"sessionId":SESSION,"toolCallId":"tool-1"}})).await;
        let reply = fixture.peer.read().await;
        assert_eq!(reply["id"], id);
        assert_eq!(reply["error"]["code"], -32601);
    }
    assert!(fixture.custody.admitted.lock().expect("lock").is_empty());
    fixture.client.shutdown().await;
}
