use super::{
    fixture::{Pipe, id, prompt, provider},
    wire_fixture::{Peer, Rig},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::task::TaskTracker;

pub(super) fn models() -> Value {
    json!({"data":[
        {"id":"fixture","model":"fixture","description":"Fixture","hidden":false,
         "displayName":"Fixture","isDefault":true,
         "inputModalities":["text","image"],"defaultReasoningEffort":"low",
         "supportedReasoningEfforts":[{"reasoningEffort":"low","description":"Low"},
                                      {"reasoningEffort":"high","description":"High"}]},
        {"id":"alternative","model":"alternative","description":"Alternative","hidden":false,
         "displayName":"Alternative","isDefault":false,
         "inputModalities":["text","image"],"defaultReasoningEffort":"medium",
         "supportedReasoningEfforts":[{"reasoningEffort":"medium","description":"Medium"}]},
        {"id":"bare","model":"bare","description":"Bare","hidden":false,
         "displayName":"Bare","isDefault":false,"inputModalities":["text"],
         "defaultReasoningEffort":"none","supportedReasoningEfforts":[]}
    ],"nextCursor":null})
}

pub(super) fn modes() -> Value {
    json!({"data":[{"mode":"default","name":"Default"},{"mode":"plan","name":"Plan"}]})
}

impl Rig {
    pub async fn accept(&mut self) -> Peer {
        let mut peer = self.accept_socket().await;
        let params = peer.answer("model/list", models()).await;
        assert_eq!(params["limit"], 50);
        peer.answer("collaborationMode/list", modes()).await;
        peer
    }
}

impl Peer {
    pub async fn empty_skills(&mut self) {
        let params = self.answer("skills/list", json!({"data":[]})).await;
        assert_eq!(params["cwds"], json!(["/fixture"]));
    }

    pub async fn repair_history(&mut self, turns: Vec<Value>, items: Vec<Value>) {
        self.history(turns, items).await;
        self.empty_skills().await;
    }
}

#[tokio::test]
async fn read_only_history_pages_without_resuming_an_external_writer() {
    use provider_session_machines::harness_lifecycle::{
        HarnessSessionId, ReplayCompleteness, SessionObservation,
    };
    use session_event_model::{SourceItemKey, TypedItemFact};
    let (client, server) = tokio::io::duplex(65536);
    let provider = provider(
        Arc::new(Pipe(Mutex::new(Some(client)))),
        Default::default(),
        Arc::new(router_clock::ManualClock::new(
            "2030-01-01T00:00:00Z".parse().unwrap(),
        )),
        TaskTracker::new(),
    );
    let session = HarnessSessionId(id(8).to_string());
    let scripted = async {
        let mut socket = tokio_tungstenite::accept_async(server).await.unwrap();
        for method in [
            "initialize",
            "initialized",
            "thread/turns/list",
            "thread/items/list",
            "thread/items/list",
        ] {
            let frame = socket.next().await.unwrap().unwrap();
            let call: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            assert_eq!(call["method"], method);
            let params = &call["params"];
            if method.starts_with("thread/") {
                assert_eq!(params["threadId"], session.0);
                assert_eq!(params["sortDirection"], "desc");
            }
            let result = match method {
                "initialize" => json!({}),
                "initialized" => continue,
                "thread/turns/list" => {
                    json!({"data":[{"id":"a","status":"completed"}],"nextCursor":null})
                }
                _ if params["cursor"].is_null() => {
                    json!({"data":[{"turnId":"a","item":{"id":"second","type":"agentMessage","text":"answer"}}],"nextCursor":"older"})
                }
                _ => {
                    assert_eq!(params["cursor"], "older");
                    json!({"data":[{"turnId":"a","item":{"id":"first","type":"userMessage","content":[{"text":"ask"}]}}],"nextCursor":null})
                }
            };
            socket
                .send(Message::Text(
                    json!({"id":call["id"],"result":result}).to_string().into(),
                ))
                .await
                .unwrap();
        }
    };
    let (result, ()) = tokio::join!(provider.read_only_history(session.clone()), scripted);
    let (items, completeness) = result.unwrap();
    assert_eq!(completeness, ReplayCompleteness::Complete);
    let completed: Vec<_> = items
        .into_iter()
        .filter_map(|entry| match entry {
            SessionObservation::Item(TypedItemFact::Completed { correlation }) => {
                Some(correlation.source_key)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        completed,
        ["first", "second"].map(|id| SourceItemKey::AgentNamed(id.into()))
    );
}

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
                Some("model/list") => models(),
                Some("collaborationMode/list") => modes(),
                Some("skills/list") => json!({"data":[]}),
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
