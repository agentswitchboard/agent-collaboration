use super::{Fixture, NativeApprovalPeer, Outcome, THREAD, TURN, completion};
use serde_json::json;

#[tokio::test]
async fn scheduled_approval_uses_only_the_matching_open_file_item() {
    let fixture = Fixture::new();
    let mut peer = fixture.approvals();
    let (task, mut server) = fixture.started("idle").await;
    let mut preview = json!({"method":"item/started","params":{"threadId":THREAD,"turnId":TURN,
    "item":{"type":"fileChange","id":"patch","status":"inProgress","changes":[
        {"path":"src/main.rs","kind":{"type":"update","move_path":"src/lib.rs"},"diff":"x".repeat(3000)},
        {"path":"src/old.rs","kind":{"type":"delete"},"diff":"-old"}
    ]}}});
    server.send(preview.clone()).await;
    server
        .send(
            json!({"method":"item/started","params":{"threadId":THREAD,"turnId":TURN,
            "item":{"type":"fileChange","id":"second","status":"inProgress","changes":[
                {"path":"one","kind":{"type":"add"},"diff":"+first"},
                {"path":"two","kind":{"type":"update","move_path":null},"diff":"-old\n+new"}
            ]}}}),
        )
        .await;
    for (id, item) in [(1, "unknown"), (2, "patch"), (3, "patch"), (4, "second")] {
        if id == 3 {
            preview["method"] = json!("item/completed");
            preview["params"]["item"]["status"] = json!("completed");
            server.send(preview.clone()).await;
        }
        server.send(json!({"method":"item/fileChange/requestApproval","id":id,
            "params":{"threadId":THREAD,"turnId":TURN,"itemId":item,"reason":"Move","grantRoot":"/src"}
        })).await;
        let ask = peer.asks.recv().await.unwrap();
        let offer = NativeApprovalPeer::approval_offer(&ask).unwrap();
        assert_eq!(offer.texts()[0], "Reason: Move\nRequested write root: /src");
        if id == 2 {
            assert_eq!(offer.locations()[0].path, "src/main.rs");
            assert_eq!(
                offer.texts()[1],
                format!("src/main.rs moved to src/lib.rs\n{}", "x".repeat(3000))
            );
            assert_eq!(offer.texts()[2], "src/old.rs deleted\n-old");
        } else if item == "second" {
            assert_eq!(offer.changes()[0].path, "one");
            assert_eq!(offer.changes()[0].new_text, "+first");
            assert_eq!(offer.texts()[1], "two changed\n-old\n+new");
        } else {
            assert_eq!(offer.texts()[1], "Codex did not say which files");
        }
        peer.decide(&ask, 3);
        assert_eq!(
            server.receive().await,
            json!({"id":id,"result":{"decision":"decline"}})
        );
    }
    server.send(completion("completed")).await;
    fixture.terminal(task, Outcome::TurnFinished {}).await;
}
