use super::{RouterMcpEndpointUrl, ToolSchemaPatterns, run_mcp_stdio_bridge};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};

#[tokio::test]
async fn a_restart_on_a_notification_refreshes_the_open_client_once() {
    switchboard_outbound_tls::install_post_quantum_tls_provider().unwrap();
    let restarted = Arc::new(AtomicBool::new(false));
    let state = restarted.clone();
    let handler = move |body: String| {
        let changed = state.load(Ordering::SeqCst);
        async move {
            let call: Value = serde_json::from_str(&body).unwrap();
            let version = if changed { "new" } else { "old" };
            let tool = json!({
                "name": "example", "inputSchema": {"type": "object"},
                "outputSchema": {"type": "object", "title": version}
            });
            let reply = json!({"jsonrpc":"2.0","id":call.get("id"),"result":{"tools":[tool]}});
            ([("x-router-boot-epoch", version)], axum::Json(reply))
        }
    };
    let router = axum::Router::new().route("/mcp/session", axum::routing::post(handler));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let endpoint = RouterMcpEndpointUrl::parse(&format!(
        "http://{}/mcp/session",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let (mut client, input) = duplex(4096);
    let (output, reader) = duplex(4096);
    let mut replies = BufReader::new(reader).lines();
    let clock = Arc::new(router_clock::ManualClock::new(
        "2026-11-29T00:00:00Z".parse().unwrap(),
    ));
    let bridge = tokio::spawn(run_mcp_stdio_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        clock,
        input,
        output,
    ));
    for (id, title) in [(1, "old"), (2, "new"), (3, "new")] {
        if id == 2 {
            restarted.store(true, Ordering::SeqCst);
            client
                .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")
                .await
                .unwrap();
            let notice: Value =
                serde_json::from_str(&replies.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(
                notice,
                json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})
            );
        }
        let call = json!({"jsonrpc":"2.0","id":id,"method":"tools/list"});
        client
            .write_all(format!("{call}\n").as_bytes())
            .await
            .unwrap();
        let reply: Value =
            serde_json::from_str(&replies.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(reply.get("id"), Some(&json!(id)));
        assert_eq!(
            reply.pointer("/result/tools/0/outputSchema/title"),
            Some(&json!(title))
        );
    }
    drop(client);
    bridge.await.unwrap().unwrap();
    assert!(replies.next_line().await.unwrap().is_none());
    server.abort();
}
