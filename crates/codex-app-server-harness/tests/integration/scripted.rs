use super::fixture::{Pipe, id, prompt, provider};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::task::TaskTracker;

#[tokio::test]
async fn one_take_one_turn_and_no_grant_to_an_unknown_request() {
    let (client, server) = tokio::io::duplex(65536);
    let tasks = TaskTracker::new();
    let provider = provider(
        Arc::new(Pipe(Mutex::new(Some(client)))),
        Default::default(),
        Arc::new(router_clock::ManualClock::new(
            "2030-01-01T00:00:00Z".parse().unwrap(),
        )),
        tasks.clone(),
    );
    let scripted = async move {
        let mut socket = tokio_tungstenite::accept_async(server).await.unwrap();
        let mut starts = 0;
        while let Some(frame) = socket.next().await {
            let call: Value = serde_json::from_str(frame.unwrap().to_text().unwrap()).unwrap();
            let result = match call["method"].as_str() {
                Some("account/read") => json!({"account":null,"requiresOpenaiAuth":false}),
                Some("initialize") => json!({}),
                Some("initialized") => continue,
                Some("thread/start") => {
                    assert_eq!(call["params"]["ephemeral"], false);
                    json!({"thread":{"id":id(8)}})
                }
                Some("turn/start") => {
                    starts += 1;
                    assert_eq!(call["params"]["input"][0]["text"], "M5C-contract");
                    assert!(call["params"]["clientUserMessageId"].is_string());
                    json!({"turn":{"id":id(9)}})
                }
                Some("thread/unsubscribe") => break,
                None => {
                    assert_eq!(call["id"], 0);
                    assert_eq!(call["error"]["code"], -32601);
                    socket.send(Message::Text(json!({"method":"turn/completed","params":{"threadId":id(8),"turn":{"id":id(9),"status":"completed","items":[{"type":"agentMessage","id":id(10),"text":"M5C-reply"}]}}}).to_string().into())).await.unwrap();
                    continue;
                }
                other => panic!("unexpected method {other:?}"),
            };
            socket
                .send(Message::Text(
                    json!({"id":call["id"],"result":result}).to_string().into(),
                ))
                .await
                .unwrap();
            if call["method"] == "turn/start" {
                socket.send(Message::Text(json!({"id":0,"method":"new/requestApproval","params":{"threadId":id(8),"turnId":id(9)}}).to_string().into())).await.unwrap()
            }
        }
        assert_eq!(starts, 1);
    };
    tokio::join!(scripted, prompt(&provider, "/fixture".into()));
    tasks.close();
    tasks.wait().await;
}
