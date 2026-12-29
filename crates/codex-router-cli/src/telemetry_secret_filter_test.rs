//! Wire-frame diagnostics stay out of every log at normal and trace verbosity, through each
//! cap on its own and both together; the crates' warnings and the Host's lifecycle events stay
//! visible.

use std::io;
use std::sync::{Arc, Mutex};

use tracing_subscriber::filter::FilterExt;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Filter, Layer, SubscriberExt};
use tracing_subscriber::{EnvFilter, Registry};

use super::super::effective_log_filter;
use super::secret_suppression_filter;

const ACCOUNT_SENTINEL: &str = "synthetic-account-sentinel@example.invalid";
const TOKEN_SENTINEL: &str = "synthetic-token-sentinel-7f4e";
const BEARER_SENTINEL: &str = "sb_mcp_test_sentinel_do_not_leak";
/// A session secret as a parent approval call frame would carry it.
const SESSION_SECRET_SENTINEL: &str = "synthetic-session-secret-sentinel-41c9";

/// Every `RUST_LOG` that tries to raise the capped targets.
const RAISING_CONFIGURATIONS: [Option<&str>; 4] = [
    None,
    Some("trace"),
    Some(
        "agent_client_protocol::jsonrpc::transport_actor=trace,agent_client_protocol::jsonrpc::incoming_actor=trace",
    ),
    Some("trace,tungstenite=trace,tokio_tungstenite=trace"),
];

#[derive(Clone)]
struct BufferWriter(Arc<Mutex<Vec<u8>>>);

impl io::Write for BufferWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("log buffer lock poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'writer> MakeWriter<'writer> for BufferWriter {
    type Writer = Self;

    fn make_writer(&'writer self) -> Self::Writer {
        self.clone()
    }
}

/// Everything `filter` lets through of one representative burst of diagnostics.
fn capture(filter: impl Filter<Registry> + Send + Sync + 'static) -> String {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::registry().with(
        tracing_subscriber::fmt::layer()
            .with_writer(BufferWriter(Arc::clone(&bytes)))
            .without_time()
            .with_filter(filter),
    );
    tracing::subscriber::with_default(subscriber, emit_diagnostics);
    String::from_utf8(bytes.lock().expect("captured logs lock").clone())
        .expect("formatted logs are UTF-8")
}

fn emit_diagnostics() {
    let malformed_frame = format!(
        r#"{{"method":"_auth/status_update","account":"{ACCOUNT_SENTINEL}","token":"{TOKEN_SENTINEL}""#
    );
    let outgoing_bearer_frame = format!(
        r#"{{"method":"session/new","params":{{"mcpServers":[{{"headers":[{{"name":"Authorization","value":"Bearer {BEARER_SENTINEL}"}}]}}]}}}}"#
    );
    let malformed_error = serde_json::json!({
        "code": -32700,
        "message": "parse error",
        "data": {"line": malformed_frame},
    });
    let central_frame = format!(
        r#"Frame {{ payload: "{{\"kind\":\"callCentral\",\"request\":{{\"sessionSecret\":\"{SESSION_SECRET_SENTINEL}\"}}}}" }}"#
    );
    tracing::trace!(
        target: "agent_client_protocol::jsonrpc::transport_actor",
        message = %malformed_frame,
        "Received JSON-RPC message"
    );
    tracing::trace!(
        target: "agent_client_protocol::jsonrpc::transport_actor",
        payload = %outgoing_bearer_frame,
        "outgoing"
    );
    tracing::warn!(
        target: "agent_client_protocol::jsonrpc::incoming_actor",
        error = ?malformed_error,
        "Invalid transport input, sending error response"
    );
    // tungstenite's own shapes: the outgoing frame at trace, frame details at debug, and
    // connection chatter at info, each carrying the frame.
    tracing::trace!(target: "tungstenite::protocol", "Sending frame: {central_frame}");
    tracing::debug!(target: "tungstenite::protocol::frame::frame", "{central_frame}");
    tracing::info!(target: "tokio_tungstenite::compat", "{central_frame}");
    tracing::warn!(
        target: "agent_client_protocol::jsonrpc::handlers",
        "safe ACP diagnostic remains visible"
    );
    tracing::warn!(
        target: "tungstenite::protocol",
        "safe WebSocket warning remains visible"
    );
    tracing::warn!(
        target: "tokio_tungstenite",
        "safe tokio WebSocket warning remains visible"
    );
    tracing::info!(
        target: "codex_router_host",
        "Host lifecycle diagnostic remains visible"
    );
    tracing::warn!(
        target: "codex_router_host::provider_startup_composition",
        "Claude runs on an unqualified adapter"
    );
}

fn assert_no_wire_frame(output: &str, case: &str) {
    for sentinel in [
        ACCOUNT_SENTINEL,
        TOKEN_SENTINEL,
        BEARER_SENTINEL,
        SESSION_SECRET_SENTINEL,
    ] {
        assert!(
            !output.contains(sentinel),
            "{case} leaked {sentinel}:\n{output}"
        );
    }
}

#[test]
fn wire_frame_diagnostics_are_suppressed_at_normal_and_trace_verbosity() {
    for configured in RAISING_CONFIGURATIONS {
        // Act
        let output = capture(effective_log_filter(configured).and(secret_suppression_filter()));

        // Assert
        let case = format!("{configured:?}");
        assert_no_wire_frame(&output, &case);
        for visible in [
            "safe ACP diagnostic remains visible",
            "safe WebSocket warning remains visible",
            "safe tokio WebSocket warning remains visible",
            "Host lifecycle diagnostic remains visible",
            "Claude runs on an unqualified adapter",
        ] {
            assert!(output.contains(visible), "{case} hid {visible}:\n{output}");
        }
    }
}

#[test]
fn the_appended_directives_alone_cap_every_target_a_configuration_names_no_deeper() {
    // A directive for a deeper target (`tungstenite::protocol=trace`) outranks the appended
    // caps in `EnvFilter`; the layer filter is what holds against it.
    for configured in [
        None,
        Some("trace"),
        Some("trace,tungstenite=trace,tokio_tungstenite=trace"),
    ] {
        let output = capture(effective_log_filter(configured));

        assert_no_wire_frame(&output, &format!("{configured:?}"));
        assert!(output.contains("safe WebSocket warning remains visible"));
    }
}

#[test]
fn the_layer_filter_alone_caps_tungstenite_under_a_raw_trace_filter() {
    // Arrange: a filter that asks for everything, deeper targets included, with none of the
    // appended caps.
    let raising = EnvFilter::new(
        "trace,tungstenite=trace,tungstenite::protocol=trace,tokio_tungstenite=trace,agent_client_protocol::jsonrpc::transport_actor=trace",
    );

    // Act
    let output = capture(raising.and(secret_suppression_filter()));

    // Assert
    assert_no_wire_frame(&output, "raw trace filter");
    assert!(output.contains("safe WebSocket warning remains visible"));
    assert!(output.contains("safe tokio WebSocket warning remains visible"));
}

#[test]
fn a_raw_trace_filter_without_the_caps_would_log_the_frame() {
    // The control: the sentinels do reach a log the caps do not cover.
    let output = capture(EnvFilter::new(
        "trace,tungstenite=trace,tokio_tungstenite=trace",
    ));

    assert!(output.contains(SESSION_SECRET_SENTINEL), "{output}");
}

#[test]
fn a_target_that_only_shares_a_prefix_is_not_capped() {
    assert!(super::within("tungstenite", "tungstenite"));
    assert!(super::within("tungstenite::protocol", "tungstenite"));
    assert!(!super::within("tungstenite_extras", "tungstenite"));
    assert!(!super::within("tokio", "tokio_tungstenite"));
}
