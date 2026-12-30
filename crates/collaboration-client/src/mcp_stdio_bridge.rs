//! Carries one stdio MCP client to one of the Router's HTTP MCP endpoints
//! (D84): for an agent that runs client-supplied stdio MCP servers but has no
//! HTTP MCP transport, such as Antigravity.
//!
//! The Router's endpoints are stateless streamable HTTP with JSON replies, so
//! each newline-delimited JSON-RPC message read from the client is one POST.
//! A request gets exactly one line back: the endpoint's reply with the
//! request's own id, or a JSON-RPC error for that id when the endpoint gives
//! none. A notification, or a response the client sends, gets nothing back.
//!
//! Each message is at most `MAX_MESSAGE_BYTES`. Up to `MAX_IN_FLIGHT` calls
//! wait for their endpoint answers without a call deadline. The next call
//! waits for a place. Once input closes the bridge allows `EOF_DRAIN` for
//! outstanding work. It follows no redirect and stops on output failure.

use serde_json::Value;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _,
};
use tokio::sync::{Notify, Semaphore, mpsc};
use zeroize::Zeroizing;

/// The largest bearer token file the bridge will read (prevents unbounded reads).
const MAX_BEARER_TOKEN_FILE_BYTES: u64 = 4096;

#[path = "mcp_stdio_bridge_headers.rs"]
mod headers;
#[path = "mcp_stdio_bridge_reply.rs"]
mod reply;

/// The largest message the bridge carries in either direction.
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// The most requests the bridge has outstanding at the endpoint at once.
const MAX_IN_FLIGHT: usize = 64;

/// How long the bridge waits, once its input has ended, for requests still
/// running before it abandons them.
pub const EOF_DRAIN: Duration = Duration::from_secs(30);

/// Bounds only the wait to queue a reply behind unread output. The call
/// itself can wait as long as the endpoint needs to answer.
const UNREAD_OUTPUT_TIMEOUT: Duration = Duration::from_secs(300);

/// How long the bridge waits to connect to the endpoint.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// A Router MCP endpoint the bridge may carry a client to: plain HTTP on the
/// loopback interface at an explicit port, and exactly one endpoint's path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RouterMcpEndpointUrl(reqwest::Url);

/// How the bridge hands the client the tool schemas the endpoint lists.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ToolSchemaPatterns {
    /// As the Router serves them: JSON Schema's ECMA-262 patterns.
    #[default]
    AsServed,
    /// Rewritten for a client that compiles patterns with RE2
    /// (Antigravity; see `re2_schema_patterns`).
    Re2,
}

/// Why the bridge cannot start or keep carrying its client.
#[derive(Debug, thiserror::Error)]
pub enum McpStdioBridgeError {
    /// The URL given is not a Router MCP endpoint. The URL itself is not
    /// repeated, in case it carries a credential.
    #[error("the MCP endpoint URL is refused: {0}")]
    InvalidEndpointUrl(&'static str),
    /// The bearer token file could not be read or held an invalid token; the
    /// token itself is never repeated.
    #[error("the MCP bearer token file is refused: {0}")]
    InvalidBearerTokenFile(&'static str),
    #[error("the HTTP client could not be built: {0}")]
    Client(#[source] reqwest::Error),
    #[error("reading the client's input failed: {0}")]
    Input(#[source] std::io::Error),
    #[error("writing to the client failed: {0}")]
    Output(#[source] std::io::Error),
    #[error("a client message is larger than {MAX_MESSAGE_BYTES} bytes")]
    MessageTooLarge,
    #[error("the client stopped reading the bridge's output")]
    ClientStoppedReading,
    #[error("requests were still running {EOF_DRAIN:?} after the client's input ended")]
    DrainTimedOut,
}

impl RouterMcpEndpointUrl {
    /// Accepts only `http://` at `127.0.0.1`, `localhost` or `[::1]`, an
    /// explicit nonzero port, no credentials, query or fragment, and one of
    /// the Router's MCP endpoint paths.
    pub fn parse(url: &str) -> Result<Self, McpStdioBridgeError> {
        use McpStdioBridgeError::InvalidEndpointUrl;
        let parsed = reqwest::Url::parse(url).map_err(|_| InvalidEndpointUrl("not a URL"))?;
        if parsed.scheme() != "http" {
            return Err(InvalidEndpointUrl("only http is carried"));
        }
        if !matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")) {
            return Err(InvalidEndpointUrl("only a loopback host is carried"));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(InvalidEndpointUrl("a URL with credentials is refused"));
        }
        if parsed.port().is_none_or(|port| port == 0) {
            return Err(InvalidEndpointUrl("an explicit nonzero port is required"));
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(InvalidEndpointUrl("a query or fragment is refused"));
        }
        if !collaboration_protocol::McpEndpoint::ALL
            .into_iter()
            .any(|endpoint| endpoint.path() == parsed.path())
        {
            return Err(InvalidEndpointUrl("the path is no Router MCP endpoint"));
        }
        Ok(Self(parsed))
    }
}

/// Reads a Hop 1 bearer token once from `path` into a `Zeroizing<String>`,
/// rejecting symlinks/non-regular files, group/world-accessible permissions
/// (`mode & 0o077 != 0` on Unix), unreadable, oversized (`> 4096` bytes), empty,
/// or invalid header values without ever echoing the token in error text.
pub fn load_bearer_token_file(path: &Path) -> Result<Zeroizing<String>, McpStdioBridgeError> {
    use McpStdioBridgeError::InvalidBearerTokenFile;
    let link_meta = std::fs::symlink_metadata(path)
        .map_err(|_| InvalidBearerTokenFile("could not inspect bearer token file"))?;
    if !link_meta.file_type().is_file() {
        return Err(InvalidBearerTokenFile(
            "bearer token path must be a regular file (symlinks and directories are rejected)",
        ));
    }
    let file = std::fs::File::open(path)
        .map_err(|_| InvalidBearerTokenFile("could not open bearer token file"))?;
    let opened_meta = file
        .metadata()
        .map_err(|_| InvalidBearerTokenFile("could not inspect opened bearer token file"))?;
    if !opened_meta.file_type().is_file() {
        return Err(InvalidBearerTokenFile(
            "bearer token path must be a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        if link_meta.dev() != opened_meta.dev() || link_meta.ino() != opened_meta.ino() {
            return Err(InvalidBearerTokenFile(
                "bearer token file changed during open",
            ));
        }
        if opened_meta.permissions().mode() & 0o077 != 0 {
            return Err(InvalidBearerTokenFile(
                "bearer token file has insecure permissions; owner-only mode (0600) is required",
            ));
        }
    }
    let mut raw = Zeroizing::new(Vec::new());
    file.take(MAX_BEARER_TOKEN_FILE_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|_| InvalidBearerTokenFile("could not read bearer token file"))?;
    if raw.len() as u64 > MAX_BEARER_TOKEN_FILE_BYTES {
        return Err(InvalidBearerTokenFile(
            "bearer token file exceeds 4096 bytes",
        ));
    }
    let text = Zeroizing::new(
        String::from_utf8(std::mem::take(&mut *raw))
            .map_err(|_| InvalidBearerTokenFile("bearer token file is not valid UTF-8"))?,
    );
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(InvalidBearerTokenFile("bearer token file is empty"));
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(InvalidBearerTokenFile(
            "bearer token must not contain whitespace",
        ));
    }
    let header_value = Zeroizing::new(format!("Bearer {trimmed}"));
    reqwest::header::HeaderValue::from_str(header_value.as_str())
        .map_err(|_| InvalidBearerTokenFile("bearer token is not a valid HTTP header value"))?;
    Ok(Zeroizing::new(trimmed.to_owned()))
}

/// Carries newline-delimited JSON-RPC from `input` to `endpoint` and its
/// replies to `output`, until `input` ends and every request is answered or
/// `EOF_DRAIN` has passed on `clock`.
pub async fn run_mcp_stdio_bridge(
    endpoint: RouterMcpEndpointUrl,
    tool_schema_patterns: ToolSchemaPatterns,
    clock: Arc<dyn router_clock::RuntimeClock>,
    input: impl AsyncRead + Unpin,
    output: impl AsyncWrite + Unpin + Send + 'static,
) -> Result<(), McpStdioBridgeError> {
    run_mcp_stdio_bridge_with_bearer_token(
        endpoint,
        tool_schema_patterns,
        None,
        clock,
        input,
        output,
    )
    .await
}

/// Like [`run_mcp_stdio_bridge`], attaching `Authorization: Bearer <token>` on
/// every HTTP POST when `bearer_token` is supplied.
pub async fn run_mcp_stdio_bridge_with_bearer_token(
    endpoint: RouterMcpEndpointUrl,
    tool_schema_patterns: ToolSchemaPatterns,
    bearer_token: Option<Zeroizing<String>>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    input: impl AsyncRead + Unpin,
    output: impl AsyncWrite + Unpin + Send + 'static,
) -> Result<(), McpStdioBridgeError> {
    run_mcp_stdio_bridge_with_rex(
        endpoint,
        tool_schema_patterns,
        bearer_token,
        clock,
        input,
        output,
        None,
    )
    .await
}

/// Run the bridge while the Host checks the chat's pane. Binding ends with the
/// bridge and never owns a request permit or writes to the client.
pub async fn run_mcp_stdio_bridge_with_rex(
    endpoint: RouterMcpEndpointUrl,
    tool_schema_patterns: ToolSchemaPatterns,
    bearer_token: Option<Zeroizing<String>>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    input: impl AsyncRead + Unpin,
    output: impl AsyncWrite + Unpin + Send + 'static,
    rex: Option<(crate::RexPaneOfChat, PathBuf)>,
) -> Result<(), McpStdioBridgeError> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .map_err(|error| McpStdioBridgeError::Client(error.without_url()))?;
    let session = Arc::new(BridgeSession {
        client,
        endpoint,
        tool_schema_patterns,
        bearer_token,
        rex,
        admitted_call: Notify::new(),
        last_boot_epoch: Mutex::new(None),
        protocol_version: Mutex::new(None),
    });
    let bridge = forward_messages(session.clone(), clock.clone(), input, output);
    tokio::pin!(bridge);
    if let Some((pane, root)) = &session.rex {
        let bind = async {
            if !pane.try_bind(root, clock.as_ref()).await {
                // notify_one retains a call that completed during the first exchange.
                session.admitted_call.notified().await;
                pane.announce(root, clock.as_ref()).await;
            }
        };
        tokio::select! {
            biased;
            () = bind => {}
            result = &mut bridge => return result,
        }
    }
    bridge.await
}

async fn forward_messages(
    session: Arc<BridgeSession>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    input: impl AsyncRead + Unpin,
    output: impl AsyncWrite + Unpin + Send + 'static,
) -> Result<(), McpStdioBridgeError> {
    let (lines, mut writer) = spawn_writer(output);
    let permits = Arc::new(Semaphore::new(MAX_IN_FLIGHT));
    let mut input = tokio::io::BufReader::new(input);
    let mut in_flight = tokio::task::JoinSet::new();
    let mut message = Vec::new();
    loop {
        message.clear();
        // A client that stops reading ends the bridge at once, even while its
        // input stays open and silent; a half-read line is moot then.
        let mut limited = (&mut input).take(MAX_MESSAGE_BYTES as u64 + 1);
        let read = tokio::select! {
            biased;
            () = lines.closed() => {
                return stop_for_closed_output(in_flight, lines, writer).await;
            }
            read = limited.read_until(b'\n', &mut message) => {
                read.map_err(McpStdioBridgeError::Input)?
            }
        };
        if read == 0 {
            break;
        }
        let line_length = message.len() - usize::from(message.last() == Some(&b'\n'));
        if line_length > MAX_MESSAGE_BYTES {
            in_flight.abort_all();
            return Err(McpStdioBridgeError::MessageTooLarge);
        }
        let Ok(text) = std::str::from_utf8(&message) else {
            continue;
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        // Each call keeps its place until answered. When all 64 are taken
        // the next call waits here, still watching for output failure.
        let permit = tokio::select! {
            biased;
            () = lines.closed() => {
                return stop_for_closed_output(in_flight, lines, writer).await;
            }
            permit = Arc::clone(&permits).acquire_owned() => permit,
        };
        let Ok(permit) = permit else {
            break;
        };
        let session = Arc::clone(&session);
        let lines = lines.clone();
        let clock = Arc::clone(&clock);
        let text = text.to_owned();
        in_flight.spawn(async move {
            let _permit = permit;
            if let Some(reply) = session.forward(&text, &lines, clock.as_ref()).await {
                let _sent_or_given_up =
                    router_clock::timeout(clock.as_ref(), UNREAD_OUTPUT_TIMEOUT, lines.send(reply))
                        .await;
            }
        });
        while in_flight.try_join_next().is_some() {}
    }
    // Within one bound: the requests still running finish, and the writer
    // hands their replies on, while a client that stops reading ends it.
    let mut held_lines = Some(lines);
    let drained = router_clock::timeout(clock.as_ref(), EOF_DRAIN, async {
        while let Some(lines) = held_lines.as_ref() {
            let all_finished = tokio::select! {
                biased;
                () = lines.closed() => return Err(McpStdioBridgeError::ClientStoppedReading),
                joined = in_flight.join_next() => joined.is_none(),
            };
            if all_finished {
                held_lines = None;
            }
        }
        (&mut writer)
            .await
            .map_err(|error| McpStdioBridgeError::Output(std::io::Error::other(error)))?
    })
    .await;
    match drained {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            // Still holding the sender means the client stopped reading
            // before the writer was awaited; otherwise the writer itself ended.
            if let Some(lines) = held_lines {
                return stop_for_closed_output(in_flight, lines, writer).await;
            }
            in_flight.abort_all();
            while in_flight.join_next().await.is_some() {}
            Err(error)
        }
        Err(_) => {
            // The bound has passed: neither a request nor a writer stalled on
            // a full output holds the exit. The output is released before
            // returning.
            in_flight.abort_all();
            drop(held_lines);
            writer.abort();
            let _aborted = writer.await;
            Err(McpStdioBridgeError::DrainTimedOut)
        }
    }
}

/// Ends the bridge for a client that stopped reading: every request is
/// aborted and the writer is stopped and joined, releasing the output.
async fn stop_for_closed_output(
    mut in_flight: tokio::task::JoinSet<()>,
    lines: mpsc::Sender<String>,
    writer: tokio::task::JoinHandle<Result<(), McpStdioBridgeError>>,
) -> Result<(), McpStdioBridgeError> {
    in_flight.abort_all();
    drop(lines);
    writer.abort();
    let _stopped = writer.await;
    while in_flight.join_next().await.is_some() {}
    Err(McpStdioBridgeError::ClientStoppedReading)
}

/// One client's endpoint and the version agreed at `initialize` for messages
/// that carry no protocol version of their own.
struct BridgeSession {
    rex: Option<(crate::RexPaneOfChat, PathBuf)>,
    admitted_call: Notify,
    client: reqwest::Client,
    endpoint: RouterMcpEndpointUrl,
    tool_schema_patterns: ToolSchemaPatterns,
    bearer_token: Option<Zeroizing<String>>,
    last_boot_epoch: Mutex<Option<String>>,
    protocol_version: Mutex<Option<reqwest::header::HeaderValue>>,
}

#[cfg(test)]
#[path = "mcp_stdio_bridge_upgrade_test.rs"]
mod upgrade_tests;
impl BridgeSession {
    fn observe_boot(&self, epoch: &str) -> bool {
        let mut last = self
            .last_boot_epoch
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if last.as_deref() == Some(epoch) {
            return false;
        }
        last.replace(epoch.to_owned()).is_some()
    }
    /// Posts one client message; returns the line to write back, if any.
    async fn forward(
        &self,
        message: &str,
        lines: &mpsc::Sender<String>,
        clock: &dyn router_clock::RuntimeClock,
    ) -> Option<String> {
        let parsed = serde_json::from_str::<Value>(message).ok();
        let request_id = parsed.as_ref().and_then(reply::request_id);
        let method = parsed
            .as_ref()
            .and_then(|value| value.get("method"))
            .and_then(Value::as_str);
        let is_initialize = method == Some("initialize");
        let rewrites_tool_list =
            method == Some("tools/list") && self.tool_schema_patterns == ToolSchemaPatterns::Re2;
        let initialized_version = self
            .protocol_version
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut request = self
            .client
            .post(self.endpoint.0.clone())
            .headers(headers::post_headers(parsed.as_ref(), initialized_version))
            .body(message.to_owned());
        if let Some(token) = &self.bearer_token {
            let formatted = Zeroizing::new(format!("Bearer {}", token.as_str()));
            if let Ok(mut value) = reqwest::header::HeaderValue::from_str(formatted.as_str()) {
                value.set_sensitive(true);
                request = request.header(reqwest::header::AUTHORIZATION, value);
            }
        }
        let response = request.send().await;
        if let Ok(reply) = &response
            && let Some(epoch) = reply
                .headers()
                .get("x-router-boot-epoch")
                .and_then(|value| value.to_str().ok())
            && self.observe_boot(epoch)
        {
            let notification =
                r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#.to_owned();
            let _sent =
                router_clock::timeout(clock, UNREAD_OUTPUT_TIMEOUT, lines.send(notification)).await;
        }
        // A notification or a response the client sent is never answered.
        let id = request_id?;
        let ok = response
            .as_ref()
            .is_ok_and(|r| r.status() == reqwest::StatusCode::OK);
        let mut reply = match response {
            Ok(response) => reply::read_reply(response, &id).await,
            Err(error) => Err(format!(
                "the Router MCP endpoint is unreachable: {}",
                error.without_url()
            )),
        };
        if let Ok(body) = reply.as_mut() {
            if ok
                && method == Some("tools/call")
                && let Some((pane, _)) = &self.rex
                && let Some(call) = parsed.as_ref()
                && admitted_tool_reply(call, body, &pane.session_id, self.bearer_token.is_some())
            {
                self.admitted_call.notify_one();
            }
            if is_initialize {
                self.remember_protocol_version(body);
            }
            if rewrites_tool_list {
                crate::re2_schema_patterns::rewrite_tool_list_patterns(body);
            }
        }
        Some(match reply {
            Ok(body) => body.to_string(),
            Err(reason) => reply::error_reply(id, &reason),
        })
    }

    fn remember_protocol_version(&self, reply: &Value) {
        let version = reply
            .pointer("/result/protocolVersion")
            .and_then(Value::as_str)
            .and_then(|version| reqwest::header::HeaderValue::from_str(version).ok());
        if let Some(version) = version {
            *self
                .protocol_version
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(version);
        }
    }
}

/// A reply is a cue to ask the Host again. The Host still verifies admission
/// and process ancestry independently. Local inbox and address reads can
/// succeed before an interactive chat is admitted.
fn admitted_tool_reply(call: &Value, reply: &Value, session: &str, bearer: bool) -> bool {
    let Some(name) = call.pointer("/params/name").and_then(Value::as_str) else {
        return false;
    };
    let caller = call
        .pointer("/params/arguments/callerSessionId")
        .and_then(Value::as_str);
    if caller.is_some_and(|id| id != session)
        || (!bearer && (caller.is_none() || matches!(name, "message_inbox" | "message_address")))
    {
        return false;
    }
    let Some(result) = reply.get("result").filter(|value| value.is_object()) else {
        return false;
    };
    let structured = result.get("structuredContent").unwrap_or(&Value::Null);
    reply.get("error").is_none()
        && matches!(result.get("isError"), None | Some(Value::Bool(false)))
        && !matches!(
            structured.get("kind").and_then(Value::as_str),
            Some("refused" | "sessionNotAdmitted" | "authenticationRequired")
        )
        && structured.pointer("/result/state").and_then(Value::as_str) != Some("refused")
}

/// One writer owns the client's output, so replies never interleave; it
/// stops at the first failed write, which the reading loop then sees.
fn spawn_writer(
    output: impl AsyncWrite + Unpin + Send + 'static,
) -> (
    mpsc::Sender<String>,
    tokio::task::JoinHandle<Result<(), McpStdioBridgeError>>,
) {
    let (lines, mut queued) = mpsc::channel::<String>(MAX_IN_FLIGHT);
    let writer = tokio::spawn(async move {
        let mut output = output;
        while let Some(line) = queued.recv().await {
            let written = async {
                output.write_all(line.as_bytes()).await?;
                output.write_all(b"\n").await?;
                output.flush().await
            }
            .await;
            if let Err(error) = written {
                queued.close();
                return Err(McpStdioBridgeError::Output(error));
            }
        }
        Ok(())
    });
    (lines, writer)
}

#[cfg(test)]
#[path = "mcp_stdio_bridge_test.rs"]
mod tests;

#[cfg(test)]
#[path = "mcp_stdio_bridge_auth_test.rs"]
mod auth_tests;
