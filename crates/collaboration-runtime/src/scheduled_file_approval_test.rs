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
        let description = offer.description.as_ref().unwrap().as_str();
        if id == 2 {
            assert_eq!(
                offer.subject.as_ref().unwrap().as_str(),
                "src/main.rs and 1 more"
            );
            assert!(description.starts_with(concat!(
                "Reason: Move\nRequested write root: /src\n",
                "src/main.rs moved to src/lib.rs\nsrc/old.rs deleted\n\nDiff for src/main.rs\nxxx"
            )));
            assert_eq!(description.chars().count(), 2000);
            assert!(description.ends_with('…'));
        } else if item == "second" {
            assert_eq!(offer.subject.as_ref().unwrap().as_str(), "one and 1 more");
            assert_eq!(
                description,
                concat!(
                    "Reason: Move\nRequested write root: /src\n",
                    "one added\ntwo changed\n\nDiff for one\n+first\nDiff for two\n-old\n+new"
                )
            );
        } else {
            assert_eq!(
                description,
                "Reason: Move\nRequested write root: /src\nCodex did not say which files"
            );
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
