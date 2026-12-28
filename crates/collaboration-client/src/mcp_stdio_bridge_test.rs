//! Oracle: D84 "the Router's own tools must be usable by an agent on every
//! harness, Antigravity included, as tools or through MCP" and the stdio MCP
//! exchange of the Antigravity real-session record (discover, initialize,
//! notifications, tools/list, tools/call). The bridge must carry each
//! message to the endpoint unchanged and each reply back, answer every
//! request even when the endpoint cannot, and never stall one call on another.

use super::*;
use axum::{
    Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::json;
use std::sync::Arc;
use tokio::io::{BufReader, duplex};
use tokio::sync::Notify;

/// What the stub endpoint received: each message's body and headers.
#[derive(Default)]
struct Received {
    messages: Mutex<Vec<(Value, HeaderMap)>>,
    second_arrived: Notify,
}

async fn stub_endpoint(
    State(received): State<Arc<Received>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let message: Value = serde_json::from_str(&body).expect("the bridge forwards JSON");
    let count = {
        let mut messages = received.messages.lock().expect("received");
        messages.push((message.clone(), headers));
        messages.len()
    };
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match method {
        "initialize" => axum::Json(json!({"jsonrpc":"2.0","id":message["id"],
            "result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},
            "serverInfo":{"name":"stub","version":"1"}}}))
        .into_response(),
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        "slow/first" => {
            received.second_arrived.notified().await;
            axum::Json(json!({"jsonrpc":"2.0","id":message["id"],"result":{"slow":true}}))
                .into_response()
        }
        "fast/second" => {
            received.second_arrived.notify_one();
            axum::Json(json!({"jsonrpc":"2.0","id":message["id"],"result":{"fast":true}}))
                .into_response()
        }
        "broken" => (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response(),
        "redirect" => (
            StatusCode::FOUND,
            [(
                axum::http::header::LOCATION,
                "http://127.0.0.1:1/mcp/session",
            )],
        )
            .into_response(),
        "huge" => "x".repeat(MAX_MESSAGE_BYTES + 1).into_response(),
        "wrong-id" => {
            axum::Json(json!({"jsonrpc":"2.0","id":"someone-else","result":{}})).into_response()
        }
        "notifications/noisy" => {
            axum::Json(json!({"jsonrpc":"2.0","id":0,"result":{}})).into_response()
        }
        "hang" => std::future::pending::<Response>().await,
        "tools/list" => axum::Json(
            json!({"jsonrpc":"2.0","id":message["id"],"result":{"tools":[
            {"name":"message_inbox","inputSchema":{"type":"object","properties":{
                "session":{"type":"string","pattern":"^[^\\u0000]+$(?![\\s\\S])"}}}}]}}),
        )
        .into_response(),
        "streamed" => (
            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
            format!(
                "event: message\ndata: {}\n\n",
                json!({"jsonrpc":"2.0","id":message["id"],"result":{"streamed":count}})
            ),
        )
            .into_response(),
        _ => axum::Json(json!({"jsonrpc":"2.0","id":message["id"],"result":{"echo":method}}))
            .into_response(),
    }
}

fn manual_clock() -> Arc<dyn router_clock::RuntimeClock> {
    Arc::new(router_clock::ManualClock::new(
        "2026-11-29T00:00:00Z".parse().expect("fixed instant"),
    ))
}

async fn serve_stub() -> (RouterMcpEndpointUrl, Arc<Received>) {
    let received = Arc::new(Received::default());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("stub listener");
    let address = listener.local_addr().expect("stub address");
    let router = Router::new()
        .route("/mcp/session", post(stub_endpoint))
        .with_state(Arc::clone(&received));
    tokio::spawn(async move { axum::serve(listener, router).await });
    let url = RouterMcpEndpointUrl::parse(&format!("http://{address}/mcp/session")).expect("url");
    (url, received)
}

/// Runs the bridge as the `codex-router mcp-stdio-bridge` entry does: after the
/// process's TLS provider is installed, which its HTTP client requires.
async fn run_bridge(
    endpoint: RouterMcpEndpointUrl,
    patterns: ToolSchemaPatterns,
    clock: Arc<dyn router_clock::RuntimeClock>,
    input: impl AsyncRead + Unpin,
    output: impl AsyncWrite + Unpin + Send + 'static,
) -> Result<(), McpStdioBridgeError> {
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
    run_mcp_stdio_bridge(endpoint, patterns, clock, input, output).await
}

/// Runs the bridge with `messages` as its input, closed after the last one,
/// and returns every line it wrote, in order.
async fn bridge(endpoint: RouterMcpEndpointUrl, messages: &[Value]) -> Vec<Value> {
    bridge_with(endpoint, ToolSchemaPatterns::AsServed, messages).await
}

/// As `bridge`, handing tool schemas over as `patterns` says.
async fn bridge_with(
    endpoint: RouterMcpEndpointUrl,
    patterns: ToolSchemaPatterns,
    messages: &[Value],
) -> Vec<Value> {
    let (mut client_input, bridge_input) = duplex(1 << 20);
    let (bridge_output, client_output) = duplex(1 << 20);
    let running = tokio::spawn(run_bridge(
        endpoint,
        patterns,
        manual_clock(),
        bridge_input,
        bridge_output,
    ));
    for message in messages {
        client_input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .expect("client writes");
    }
    drop(client_input);
    running
        .await
        .expect("bridge task")
        .expect("bridge ends cleanly at EOF");
    let mut lines = BufReader::new(client_output).lines();
    let mut written = Vec::new();
    while let Some(line) = lines.next_line().await.expect("bridge output") {
        written.push(serde_json::from_str(&line).expect("one JSON message per line"));
    }
    written
}

#[tokio::test]
async fn requests_are_answered_notifications_are_not_and_the_agreed_version_is_sent_after_initialize()
 {
    // Arrange
    let (endpoint, received) = serve_stub().await;

    let (mut client_input, bridge_input) = duplex(1 << 20);
    let (bridge_output, client_output) = duplex(1 << 20);
    let running = tokio::spawn(run_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        manual_clock(),
        bridge_input,
        bridge_output,
    ));
    let mut replies = BufReader::new(client_output).lines();

    // Act: as an MCP client does, notify only after the initialize reply.
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}});
    client_input
        .write_all(format!("{initialize}\n").as_bytes())
        .await
        .expect("client writes");
    let reply = replies
        .next_line()
        .await
        .expect("bridge output")
        .expect("initialize reply");
    let initialized = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    client_input
        .write_all(format!("{initialized}\n").as_bytes())
        .await
        .expect("client writes");
    drop(client_input);
    running
        .await
        .expect("bridge task")
        .expect("bridge ends cleanly at EOF");
    let mut written: Vec<Value> = vec![serde_json::from_str(&reply).expect("reply JSON")];
    while let Some(line) = replies.next_line().await.expect("bridge output") {
        written.push(serde_json::from_str(&line).expect("reply JSON"));
    }

    // Assert
    assert_eq!(
        written.len(),
        1,
        "only the request is answered: {written:?}"
    );
    assert_eq!(written[0]["id"], 1);
    assert_eq!(written[0]["result"]["protocolVersion"], "2025-11-25");
    let messages = received.messages.lock().expect("received");
    assert_eq!(messages.len(), 2);
    for (_, headers) in messages.iter() {
        assert_eq!(headers["content-type"], "application/json");
        assert_eq!(headers["accept"], "application/json, text/event-stream");
    }
    assert!(messages[0].1.get("mcp-protocol-version").is_none());
    assert_eq!(messages[1].1["mcp-protocol-version"], "2025-11-25");
}

#[tokio::test]
async fn a_slow_call_does_not_hold_up_a_later_one() {
    let (endpoint, _received) = serve_stub().await;

    let written = bridge(
        endpoint,
        &[
            json!({"jsonrpc":"2.0","id":"slow","method":"slow/first"}),
            json!({"jsonrpc":"2.0","id":"fast","method":"fast/second"}),
        ],
    )
    .await;

    let order: Vec<_> = written.iter().map(|reply| reply["id"].clone()).collect();
    assert_eq!(order, [json!("fast"), json!("slow")]);
}

#[tokio::test]
async fn an_endpoint_failure_still_answers_the_request_by_its_id() {
    let (endpoint, _received) = serve_stub().await;

    let written = bridge(
        endpoint,
        &[json!({"jsonrpc":"2.0","id":7,"method":"broken"})],
    )
    .await;

    assert_eq!(written.len(), 1);
    assert_eq!(written[0]["id"], 7);
    assert_eq!(written[0]["error"]["code"], -32603);
    assert!(
        written[0]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("500")),
        "{written:?}"
    );
}

#[tokio::test]
async fn an_unreachable_endpoint_answers_each_request_and_drops_notifications() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("free port");
    let address = listener.local_addr().expect("address");
    drop(listener);
    let endpoint =
        RouterMcpEndpointUrl::parse(&format!("http://{address}/mcp/session")).expect("url");

    let written = bridge(
        endpoint,
        &[
            json!({"jsonrpc":"2.0","id":"a","method":"tools/list"}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        ],
    )
    .await;

    assert_eq!(written.len(), 1, "{written:?}");
    assert_eq!(written[0]["id"], "a");
    assert!(
        written[0]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("unreachable")),
        "{written:?}"
    );
}

#[tokio::test]
async fn an_event_stream_reply_is_carried_as_its_message() {
    let (endpoint, _received) = serve_stub().await;

    let written = bridge(
        endpoint,
        &[json!({"jsonrpc":"2.0","id":3,"method":"streamed"})],
    )
    .await;

    assert_eq!(
        written,
        [json!({"jsonrpc":"2.0","id":3,"result":{"streamed":1}})]
    );
}

#[test]
fn only_a_router_mcp_endpoint_on_loopback_is_carried_to() {
    for accepted in [
        "http://127.0.0.1:1/mcp/session",
        "http://localhost:9/mcp/workspace",
        "http://[::1]:9/mcp/coordination",
    ] {
        assert!(RouterMcpEndpointUrl::parse(accepted).is_ok(), "{accepted}");
    }
    for refused in [
        "https://127.0.0.1:1/mcp/session",
        "http://10.0.0.2:1/mcp/session",
        "http://example.com:1/mcp/session",
        "http://user@127.0.0.1:1/mcp/session",
        "http://user:secret-token@127.0.0.1:1/mcp/session",
        "http://127.0.0.1/mcp/session",
        "http://127.0.0.1:0/mcp/session",
        "http://127.0.0.1:1/mcp/session?token=secret-token",
        "http://127.0.0.1:1/mcp/session#secret-token",
        "http://127.0.0.1:1/admin",
        "http://127.0.0.1:1/mcp/session/extra",
        "not a url",
    ] {
        let error = RouterMcpEndpointUrl::parse(refused).expect_err(refused);
        assert!(!error.to_string().contains("secret-token"), "{error}");
        assert!(
            !error.to_string().contains("127.0.0.1"),
            "the URL is not echoed: {error}"
        );
    }
}

/// Oracle: the upstream workaround — only a bridge started for an RE2 client
/// rewrites listed tool schema patterns; every other bridge carries them as
/// the Router serves them.
#[tokio::test]
async fn listed_tool_patterns_are_rewritten_only_for_an_re2_client() {
    let (endpoint, _received) = serve_stub().await;
    let list = json!({"jsonrpc":"2.0","id":5,"method":"tools/list","params":{}});

    let served = bridge_with(
        endpoint.clone(),
        ToolSchemaPatterns::AsServed,
        std::slice::from_ref(&list),
    )
    .await;
    let rewritten = bridge_with(endpoint, ToolSchemaPatterns::Re2, &[list]).await;

    let pattern = |reply: &[Value]| {
        reply[0]["result"]["tools"][0]["inputSchema"]["properties"]["session"]["pattern"].clone()
    };
    assert_eq!(pattern(&served), json!("^[^\\u0000]+$(?![\\s\\S])"));
    assert_eq!(pattern(&rewritten), json!("^[^\\x00]+$"));
}

#[tokio::test]
async fn a_redirect_is_not_followed_and_answers_the_request_with_an_error() {
    let (endpoint, received) = serve_stub().await;

    let written = bridge(
        endpoint,
        &[json!({"jsonrpc":"2.0","id":"r","method":"redirect"})],
    )
    .await;

    assert_eq!(written[0]["id"], "r");
    assert!(
        written[0]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("302")),
        "{written:?}"
    );
    assert_eq!(
        received.messages.lock().expect("received").len(),
        1,
        "never followed"
    );
}

#[tokio::test]
async fn a_notification_never_gets_a_line_even_when_the_endpoint_answers_it() {
    let (endpoint, _received) = serve_stub().await;

    let written = bridge(
        endpoint,
        &[json!({"jsonrpc":"2.0","method":"notifications/noisy"})],
    )
    .await;

    assert!(written.is_empty(), "{written:?}");
}

#[tokio::test]
async fn a_reply_for_another_id_answers_the_request_with_an_error() {
    let (endpoint, _received) = serve_stub().await;

    let written = bridge(
        endpoint,
        &[json!({"jsonrpc":"2.0","id":4,"method":"wrong-id"})],
    )
    .await;

    assert_eq!(written.len(), 1);
    assert_eq!(written[0]["id"], 4);
    assert!(written[0]["error"].is_object(), "{written:?}");
}

#[tokio::test]
async fn an_oversized_reply_answers_the_request_with_an_error() {
    let (endpoint, _received) = serve_stub().await;

    let written = bridge(endpoint, &[json!({"jsonrpc":"2.0","id":5,"method":"huge"})]).await;

    assert_eq!(written[0]["id"], 5);
    assert!(
        written[0]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("larger than")),
        "{written:?}"
    );
}

#[tokio::test]
async fn an_oversized_input_line_stops_the_bridge() {
    let (endpoint, _received) = serve_stub().await;
    let (mut client_input, bridge_input) = duplex(1 << 16);
    let (bridge_output, _client_output) = duplex(1 << 16);
    let running = tokio::spawn(run_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        manual_clock(),
        bridge_input,
        bridge_output,
    ));

    let writer = tokio::spawn(async move {
        let chunk = vec![b'x'; 1 << 16];
        for _ in 0..=(MAX_MESSAGE_BYTES >> 16) {
            if client_input.write_all(&chunk).await.is_err() {
                break;
            }
        }
    });
    let result = running.await.expect("bridge task");
    writer.await.expect("writer task");

    assert!(
        matches!(result, Err(McpStdioBridgeError::MessageTooLarge)),
        "{result:?}"
    );
}

#[tokio::test]
async fn requests_still_running_after_input_ends_are_abandoned_after_the_drain_bound() {
    let (endpoint, _received) = serve_stub().await;
    let clock = Arc::new(router_clock::ManualClock::new(
        "2026-11-29T00:00:00Z".parse().expect("fixed instant"),
    ));
    let (mut client_input, bridge_input) = duplex(1 << 16);
    let (bridge_output, _client_output) = duplex(1 << 16);
    let running = tokio::spawn(run_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        clock.clone(),
        bridge_input,
        bridge_output,
    ));
    client_input
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"hang\"}\n")
        .await
        .expect("client writes");
    drop(client_input);

    // Only the injected clock moves the drain bound.
    while !running.is_finished() {
        clock.advance(EOF_DRAIN).expect("advance");
        tokio::task::yield_now().await;
    }
    let result = running.await.expect("bridge task");

    assert!(
        matches!(result, Err(McpStdioBridgeError::DrainTimedOut)),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_client_that_stops_reading_ends_the_bridge_while_its_input_is_silent() {
    // Arrange: one request answered; the client closes its output and goes quiet.
    let (endpoint, _received) = serve_stub().await;
    let (mut client_input, bridge_input) = duplex(1 << 16);
    let (bridge_output, client_output) = duplex(1 << 16);
    let running = tokio::spawn(run_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        manual_clock(),
        bridge_input,
        bridge_output,
    ));
    drop(client_output);

    // Act: the reply has nowhere to go; the input stays open.
    client_input
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n")
        .await
        .expect("client writes");
    let result = running.await.expect("bridge task");

    // Assert
    assert!(
        matches!(result, Err(McpStdioBridgeError::ClientStoppedReading)),
        "{result:?}"
    );
    drop(client_input);
}

/// An output that records when the bridge lets go of it.
struct DropFlagWriter<W> {
    inner: W,
    dropped: Arc<std::sync::atomic::AtomicBool>,
}

impl<W> Drop for DropFlagWriter<W> {
    fn drop(&mut self) {
        self.dropped
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

impl<W: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for DropFlagWriter<W> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(context, bytes)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(context)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(context)
    }
}

/// Yields until `clock` shows a wait made after `checkpoint` being polled.
async fn until_a_wait_is_armed(clock: &router_clock::ManualClock, checkpoint: usize) {
    while !clock
        .wait_registrations_since(checkpoint)
        .iter()
        .any(|wait| wait.first_polled_at.is_some())
    {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_writer_stalled_on_a_full_output_cannot_hold_the_exit_past_the_drain_bound() {
    use tokio::io::AsyncReadExt as _;

    // Arrange: an output with room for 8 bytes and a reply far longer.
    let (endpoint, _received) = serve_stub().await;
    let clock = Arc::new(router_clock::ManualClock::new(
        "2026-11-29T00:00:00Z".parse().expect("fixed instant"),
    ));
    let (mut client_input, bridge_input) = duplex(1 << 16);
    let (bridge_output, mut unread_output) = duplex(8);
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let running = tokio::spawn(run_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        clock.clone(),
        bridge_input,
        DropFlagWriter {
            inner: bridge_output,
            dropped: Arc::clone(&dropped),
        },
    ));
    client_input
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":\"full\",\"method\":\"tools/list\"}\n")
        .await
        .expect("client writes");
    // The reply has reached the writer, which now fills the output and blocks.
    let mut first = [0_u8; 1];
    unread_output
        .read_exact(&mut first)
        .await
        .expect("the writer starts the reply");

    // Act: the input ends; once the drain bound is armed, it passes once.
    let checkpoint = clock.wait_checkpoint();
    drop(client_input);
    until_a_wait_is_armed(&clock, checkpoint).await;
    clock.advance(EOF_DRAIN).expect("advance");
    let result = running.await.expect("bridge task");

    // Assert: the bridge gave up and had already let go of its output.
    assert!(
        matches!(result, Err(McpStdioBridgeError::DrainTimedOut)),
        "{result:?}"
    );
    assert!(
        dropped.load(std::sync::atomic::Ordering::Acquire),
        "the output is released before DrainTimedOut returns"
    );
    let mut rest = Vec::new();
    unread_output
        .read_to_end(&mut rest)
        .await
        .expect("the output reaches its end");
    assert_eq!(first, [b'{']);
    assert!(
        rest.len() <= 8 && !rest.contains(&b'\n'),
        "the writer was stopped mid-reply, not left to finish it: {rest:?}"
    );
}

#[tokio::test]
async fn a_client_that_stops_reading_during_the_drain_ends_it_without_waiting() {
    // Arrange: one request that never answers, one answered only when the
    // test says, and a client that no longer reads.
    let (endpoint, received) = serve_stub().await;
    let clock = Arc::new(router_clock::ManualClock::new(
        "2026-11-29T00:00:00Z".parse().expect("fixed instant"),
    ));
    let (mut client_input, bridge_input) = duplex(1 << 16);
    let (bridge_output, client_output) = duplex(1 << 16);
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let running = tokio::spawn(run_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        clock.clone(),
        bridge_input,
        DropFlagWriter {
            inner: bridge_output,
            dropped: Arc::clone(&dropped),
        },
    ));
    drop(client_output);
    client_input
        .write_all(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"hang\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"slow/first\"}\n",
        )
        .await
        .expect("client writes");

    // Act: the input ends and the drain is armed; only then does the answered
    // request reply, into an output nobody reads. The clock never moves.
    let checkpoint = clock.wait_checkpoint();
    drop(client_input);
    until_a_wait_is_armed(&clock, checkpoint).await;
    received.second_arrived.notify_one();
    let result = running.await.expect("bridge task");

    // Assert: the drain, not the read loop, ended on the closed output.
    assert!(
        matches!(result, Err(McpStdioBridgeError::ClientStoppedReading)),
        "{result:?}"
    );
    assert!(
        clock
            .wait_registrations_since(checkpoint)
            .iter()
            .any(|wait| wait.first_polled_at.is_some()),
        "the drain bound was armed first"
    );
    assert!(
        dropped.load(std::sync::atomic::Ordering::Acquire),
        "the output is released before ClientStoppedReading returns"
    );
}

/// Keep every slot waiting for the endpoint, then submit one more call.
async fn saturate(client_input: &mut tokio::io::DuplexStream) -> std::io::Result<()> {
    for id in 0..MAX_IN_FLIGHT {
        let request = json!({"jsonrpc":"2.0","id":id,"method":"slow/first"});
        client_input
            .write_all(format!("{request}\n").as_bytes())
            .await?;
    }
    client_input
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":\"last\",\"method\":\"tools/list\"}\n")
        .await
}

/// Oracle: Sol Medium — with every place in flight taken by hung requests and
/// one more request waiting for a place, a client that stops reading ends the
/// bridge from that wait, with the clock never moved: a writer stalled on the
/// client's full output fails as soon as the output closes.
#[tokio::test]
async fn a_saturated_bridge_ends_when_its_client_stops_reading() {
    // Arrange: a reply stalls the writer on an 8-byte output, then 64 hung
    // requests take every place and one more waits.
    let (endpoint, received) = serve_stub().await;
    let (mut client_input, bridge_input) = duplex(1 << 16);
    let (bridge_output, mut client_output) = duplex(8);
    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let running = tokio::spawn(run_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        manual_clock(),
        bridge_input,
        DropFlagWriter {
            inner: bridge_output,
            dropped: Arc::clone(&dropped),
        },
    ));
    client_input
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":\"first\",\"method\":\"tools/list\"}\n")
        .await
        .expect("client writes");
    let mut first = [0_u8; 1];
    tokio::io::AsyncReadExt::read_exact(&mut client_output, &mut first)
        .await
        .expect("the writer starts the first reply");
    saturate(&mut client_input).await.expect("client writes");
    while received.messages.lock().expect("received").len() < 65 {
        tokio::task::yield_now().await;
    }
    assert_eq!(received.messages.lock().expect("received").len(), 65);

    // Act: the client stops reading; the clock never moves.
    drop(client_output);
    let result = running.await.expect("bridge task");

    // Assert
    assert!(
        matches!(result, Err(McpStdioBridgeError::ClientStoppedReading)),
        "{result:?}"
    );
    assert!(
        dropped.load(std::sync::atomic::Ordering::Acquire),
        "the output is released before ClientStoppedReading returns"
    );
    drop(client_input);
}

#[tokio::test]
async fn a_call_waiting_longer_than_twenty_five_minutes_gets_its_one_real_reply() {
    let (endpoint, received) = serve_stub().await;
    let clock = Arc::new(router_clock::ManualClock::new(
        "2026-11-29T00:00:00Z".parse().expect("fixed instant"),
    ));
    let (mut client_input, bridge_input) = duplex(1 << 16);
    let (bridge_output, client_output) = duplex(1 << 16);
    let running = tokio::spawn(run_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        clock.clone(),
        bridge_input,
        bridge_output,
    ));
    client_input
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"slow/first\"}\n")
        .await
        .expect("client writes");
    while received.messages.lock().expect("received").is_empty() {
        tokio::task::yield_now().await;
    }

    clock
        .advance(Duration::from_secs(25 * 60 + 1))
        .expect("advance");
    received.second_arrived.notify_one();

    let mut lines = BufReader::new(client_output).lines();
    let line = lines
        .next_line()
        .await
        .expect("bridge output")
        .expect("reply");
    assert_eq!(
        serde_json::from_str::<Value>(&line).expect("reply JSON"),
        json!({"jsonrpc":"2.0","id":9,"result":{"slow":true}})
    );
    drop(client_input);
    running.await.expect("bridge task").expect("clean EOF");
    assert!(lines.next_line().await.expect("bridge output").is_none());
}

#[tokio::test]
async fn one_endpoint_answer_admits_the_call_waiting_for_a_place() {
    let (endpoint, received) = serve_stub().await;
    let (mut client_input, bridge_input) = duplex(1 << 16);
    let (bridge_output, client_output) = duplex(1 << 16);
    let running = tokio::spawn(run_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        manual_clock(),
        bridge_input,
        bridge_output,
    ));
    saturate(&mut client_input).await.expect("client writes");
    while received.messages.lock().expect("received").len() < MAX_IN_FLIGHT {
        tokio::task::yield_now().await;
    }
    {
        let requests = received.messages.lock().expect("received");
        assert_eq!(requests.len(), 64);
        assert!(
            requests
                .iter()
                .all(|(body, _)| body["method"] == "slow/first")
        );
    }

    // Only one endpoint request can finish. The other 63 still wait.
    received.second_arrived.notify_one();
    let mut lines = BufReader::new(client_output).lines();
    let mut ids = std::collections::HashSet::new();
    for _ in 0..2 {
        let line = lines
            .next_line()
            .await
            .expect("bridge output")
            .expect("reply");
        let reply: Value = serde_json::from_str(&line).expect("reply JSON");
        assert!(reply["result"].is_object());
        assert!(ids.insert(reply["id"].clone()));
    }
    assert!(ids.contains(&json!("last")));
    assert_eq!(received.messages.lock().expect("received").len(), 65);

    received.second_arrived.notify_waiters();
    drop(client_input);
    running.await.expect("bridge task").expect("clean EOF");
    while let Some(line) = lines.next_line().await.expect("bridge output") {
        let reply: Value = serde_json::from_str(&line).expect("reply JSON");
        assert_eq!(reply["result"]["slow"], true);
        assert!(ids.insert(reply["id"].clone()));
    }
    assert_eq!(ids.len(), 65);
    assert!((0..64).all(|id| ids.contains(&json!(id))));
}

/// Oracle: Sol Medium — with the client's output open but unread, replies
/// that cannot be queued give up at the unread output deadline and free their
/// places, so the input's end is reached and the drain bound ends the bridge.
#[tokio::test]
async fn replies_stuck_behind_an_unread_output_free_their_places_at_the_deadline() {
    let (endpoint, _received) = serve_stub().await;
    let clock = Arc::new(router_clock::ManualClock::new(
        "2026-11-29T00:00:00Z".parse().expect("fixed instant"),
    ));
    let (mut client_input, bridge_input) = duplex(1 << 20);
    let (bridge_output, _unread_output) = duplex(8);
    let running = tokio::spawn(run_bridge(
        endpoint,
        ToolSchemaPatterns::AsServed,
        clock.clone(),
        bridge_input,
        bridge_output,
    ));
    // More replies than the writer, its queue and every place can hold.
    for id in 0..160 {
        client_input
            .write_all(
                format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/list\"}}\n")
                    .as_bytes(),
            )
            .await
            .expect("client writes");
    }
    drop(client_input);

    // Only the injected clock moves: unread output deadlines, then the drain bound.
    while !running.is_finished() {
        clock.advance(UNREAD_OUTPUT_TIMEOUT).expect("advance");
        tokio::task::yield_now().await;
    }
    let result = running.await.expect("bridge task");

    assert!(
        matches!(result, Err(McpStdioBridgeError::DrainTimedOut)),
        "{result:?}"
    );
}
