//! A connector call can wait for a person: its progress arrives before its answer, one the
//! client gives up is closed at the endpoint, and any number wait at once.

use super::*;
use axum::{Router, body::Body, response::Response, routing::post};
use futures_util::{StreamExt as _, stream};
use serde_json::json;
use tokio::io::{DuplexStream, duplex};

/// One call the stub endpoint holds open. The channel closes when the bridge gives it up.
struct HeldCall {
    id: Value,
    answer: mpsc::Sender<String>,
}

struct Rig {
    input: DuplexStream,
    output: tokio::io::Lines<tokio::io::BufReader<DuplexStream>>,
    held: mpsc::UnboundedReceiver<HeldCall>,
    bridge: tokio::task::JoinHandle<Result<(), McpStdioBridgeError>>,
}

impl Rig {
    async fn start() -> Self {
        switchboard_outbound_tls::install_post_quantum_tls_provider().unwrap();
        let (hold, held) = mpsc::unbounded_channel();
        let endpoint = post(move |body: String| {
            let hold = hold.clone();
            async move {
                let message: Value = serde_json::from_str(&body).unwrap();
                let (answer, events) = mpsc::channel(4);
                if message["method"] == "tools/call" {
                    let id = message["id"].clone();
                    hold.send(HeldCall { id, answer }).ok().unwrap();
                }
                let events = stream::unfold(events, |mut events| async move {
                    let event = events.recv().await?;
                    Some((Ok::<_, std::io::Error>(event), events))
                });
                Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(Body::from_stream(events.boxed()))
                    .unwrap()
            }
        });
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let router = Router::new().route("/mcp/connectors", endpoint);
        tokio::spawn(async move { axum::serve(listener, router).await });
        let url = RouterMcpEndpointUrl::parse(&format!("http://{address}/mcp/connectors")).unwrap();
        let (input, bridge_input) = duplex(1 << 20);
        let (bridge_output, output) = duplex(1 << 20);
        let clock = Arc::new(router_clock::ManualClock::new(
            "2026-12-25T00:00:00Z".parse().unwrap(),
        ));
        let bridge = tokio::spawn(run_mcp_stdio_bridge(
            url,
            ToolSchemaPatterns::AsServed,
            clock,
            bridge_input,
            bridge_output,
        ));
        Self {
            input,
            output: tokio::io::BufReader::new(output).lines(),
            held,
            bridge,
        }
    }

    async fn say(&mut self, message: Value) {
        self.input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn call(&mut self, id: u32) -> HeldCall {
        self.say(json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": "x" } }))
            .await;
        self.held.recv().await.unwrap()
    }

    async fn line(&mut self) -> Value {
        serde_json::from_str(&self.output.next_line().await.unwrap().unwrap()).unwrap()
    }
}

async fn answer(call: &HeldCall) {
    let response = json!({ "jsonrpc": "2.0", "id": call.id, "result": {} });
    call.answer
        .send(format!("data: {response}\n\n"))
        .await
        .unwrap();
}

#[tokio::test]
async fn progress_reaches_the_client_before_the_answer_however_it_is_cut() {
    let mut rig = Rig::start().await;
    let call = rig.call(1).await;
    let progress = json!({ "jsonrpc": "2.0", "method": "notifications/progress",
        "params": { "progressToken": "p", "progress": 1 } });
    let event = format!("event: message\ndata: {progress}\n\n");
    let (first, rest) = event.split_at(30);

    call.answer.send(first.to_owned()).await.unwrap();
    call.answer.send(rest.to_owned()).await.unwrap();

    assert_eq!(rig.line().await, progress);
    answer(&call).await;
    assert_eq!(rig.line().await["id"], 1);
}

#[tokio::test]
async fn a_call_the_client_gives_up_is_closed_at_the_endpoint_and_not_answered() {
    let mut rig = Rig::start().await;
    let given_up = rig.call(1).await;
    let kept = rig.call(2).await;

    rig.say(json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 1 } }))
        .await;

    given_up.answer.closed().await;
    answer(&kept).await;
    assert_eq!(rig.line().await["id"], 2);
    drop(rig.input);
    rig.bridge.await.unwrap().unwrap();
    assert!(rig.output.next_line().await.unwrap().is_none());
}

#[tokio::test]
async fn more_calls_than_another_endpoint_takes_wait_together() {
    let mut rig = Rig::start().await;
    let mut held = Vec::new();
    for id in 0..u32::try_from(MAX_IN_FLIGHT + 6).unwrap() {
        held.push(rig.call(id).await);
    }
    for call in &held {
        answer(call).await;
        assert_eq!(rig.line().await["id"], call.id);
    }
}
