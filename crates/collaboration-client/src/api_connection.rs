//! One stateless tool call per HTTP request over the owner-only API socket.
//!
//! The collaboration API is a stateless MCP server: a call needs no handshake and no session,
//! so each call is a single `tools/call` request on its own Unix-socket connection, made with
//! rmcp's Unix-socket HTTP client, to the MCP endpoint that serves the tool. Dropping a call
//! closes its connection, which cancels it on the server.
use crate::ClientError;
use collaboration_protocol::McpEndpoint;
use futures_util::StreamExt;
use rmcp::{
    model::{
        CallToolRequest, CallToolRequestParams, ClientJsonRpcMessage, ClientRequest,
        NumberOrString, ServerJsonRpcMessage, ServerNotification, ServerResult,
    },
    transport::{
        UnixSocketHttpClient,
        streamable_http_client::{StreamableHttpClient, StreamableHttpPostResponse},
    },
};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc, time::Duration};
use zeroize::Zeroizing;

/// The authority every call names; the socket, not the host, selects the server.
const API_AUTHORITY: &str = "http://localhost";
/// The MCP revision whose tool results carry `structuredContent`.
const API_PROTOCOL_VERSION: &str = "2025-11-25";
/// The default bound on one call; waits pass their own.
pub(crate) const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// A tool's answer: its structured result, or its structured tool error.
#[derive(Debug)]
pub(crate) enum ToolAnswer {
    Success(Value),
    Failure(Value),
}

#[derive(Clone)]
pub(crate) struct ApiConnection {
    client: UnixSocketHttpClient,
    config: Arc<ApiConnectionConfig>,
}

struct ApiConnectionConfig {
    clock: Arc<dyn router_clock::RuntimeClock>,
    /// The caller session's Hop 1 bearer token, presented as `Authorization: Bearer` on
    /// every call when set. Never printed.
    bearer_token: Option<Zeroizing<String>>,
}

impl ApiConnection {
    pub(crate) fn new(socket: &str, clock: Arc<dyn router_clock::RuntimeClock>) -> Self {
        Self {
            client: UnixSocketHttpClient::new(socket, API_AUTHORITY),
            config: Arc::new(ApiConnectionConfig {
                clock,
                bearer_token: None,
            }),
        }
    }

    /// The clock this connection's deadlines and minted ids read.
    pub(crate) fn clock(&self) -> &dyn router_clock::RuntimeClock {
        self.config.clock.as_ref()
    }

    /// Presents `token` as `Authorization: Bearer` on every later call.
    pub(crate) fn set_bearer_token(&mut self, token: Zeroizing<String>) {
        self.config = Arc::new(ApiConnectionConfig {
            clock: Arc::clone(&self.config.clock),
            bearer_token: Some(token),
        });
    }

    /// Calls `tool`, answering its structured result; a tool error becomes the rejection the
    /// tool published.
    pub(crate) async fn call(
        &self,
        endpoint: McpEndpoint,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, ClientError> {
        self.call_with_timeout(endpoint, tool, arguments, DEFAULT_CALL_TIMEOUT)
            .await
    }

    pub(crate) async fn call_with_timeout(
        &self,
        endpoint: McpEndpoint,
        tool: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<Value, ClientError> {
        match self
            .answer_with_timeout(endpoint, tool, arguments, timeout)
            .await?
        {
            ToolAnswer::Success(value) => Ok(value),
            ToolAnswer::Failure(failure) => Err(rejection_from_tool_failure(failure)),
        }
    }

    /// A call on a session whose server may be starting for it.
    pub(crate) async fn call_on_session(
        &self,
        tool: &str,
        arguments: Value,
        session: collaboration_protocol::SessionId,
    ) -> Result<Value, ClientError> {
        let router = self.clone();
        let is_starting = move || -> futures_util::future::BoxFuture<'static, bool> {
            let ask = crate::server_start_wait::asks_for(session.clone());
            let router = router.clone();
            Box::pin(async move {
                let answer = router
                    .call(
                        McpEndpoint::Session,
                        "codex_session_server",
                        serde_json::json!(ask),
                    )
                    .await
                    .and_then(|answer| {
                        serde_json::from_value(answer)
                            .map_err(|_| ClientError::Protocol("invalid Codex session server"))
                    });
                crate::server_start_wait::says_starting(&answer)
            })
        };
        let answer = self.exchange(McpEndpoint::Session, tool, arguments, None);
        match crate::server_start_wait::answer_or_starting(self.clock(), answer, is_starting)
            .await
            .map_err(|_| ClientError::Timeout)??
        {
            ToolAnswer::Success(value) => Ok(value),
            ToolAnswer::Failure(failure) => Err(rejection_from_tool_failure(failure)),
        }
    }

    pub(crate) async fn answer_with_timeout(
        &self,
        endpoint: McpEndpoint,
        tool: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<ToolAnswer, ClientError> {
        router_clock::timeout(
            self.config.clock.as_ref(),
            timeout,
            self.exchange(endpoint, tool, arguments, None),
        )
        .await
        .map_err(|_| ClientError::Timeout)?
    }

    /// Calls a streaming tool: each notification the server sends before the answer goes to
    /// `notified` as it arrives, then the answer is read as `call_with_timeout` reads it.
    pub(crate) async fn call_observing(
        &self,
        endpoint: McpEndpoint,
        tool: &str,
        arguments: Value,
        timeout: Duration,
        notified: &(dyn Fn(ServerNotification) + Send + Sync),
    ) -> Result<Value, ClientError> {
        let answer = router_clock::timeout(
            self.config.clock.as_ref(),
            timeout,
            self.exchange(endpoint, tool, arguments, Some(notified)),
        )
        .await
        .map_err(|_| ClientError::Timeout)??;
        match answer {
            ToolAnswer::Success(value) => Ok(value),
            ToolAnswer::Failure(failure) => Err(rejection_from_tool_failure(failure)),
        }
    }

    async fn exchange(
        &self,
        endpoint: McpEndpoint,
        tool: &str,
        arguments: Value,
        notified: Option<&(dyn Fn(ServerNotification) + Send + Sync)>,
    ) -> Result<ToolAnswer, ClientError> {
        let Value::Object(arguments) = arguments else {
            return Err(ClientError::InvalidRequest(
                "tool arguments must be an object",
            ));
        };
        let id = NumberOrString::Number(1);
        let request = ClientJsonRpcMessage::request(
            ClientRequest::CallToolRequest(CallToolRequest::new(
                CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments),
            )),
            id.clone(),
        );
        let mut headers = HashMap::new();
        headers.insert(
            http::HeaderName::from_static("mcp-protocol-version"),
            http::HeaderValue::from_static(API_PROTOCOL_VERSION),
        );
        if let Some(token) = &self.config.bearer_token {
            let header = Zeroizing::new(format!("Bearer {}", token.as_str()));
            let Ok(mut value) = http::HeaderValue::from_str(&header) else {
                return Err(ClientError::InvalidRequest(
                    "session bearer token is not a valid header value",
                ));
            };
            value.set_sensitive(true);
            headers.insert(http::header::AUTHORIZATION, value);
        }
        let response = self
            .client
            .post_message(
                Arc::from(format!("{API_AUTHORITY}{}", endpoint.path())),
                request,
                None,
                None,
                headers,
            )
            .await
            .map_err(|error| transport_failure(&error))?;
        let message = match response {
            StreamableHttpPostResponse::Json(message, _) => message,
            StreamableHttpPostResponse::Sse(mut events, _) => loop {
                let Some(event) = events.next().await else {
                    return Err(ClientError::Protocol("API stream ended without an answer"));
                };
                let event = event.map_err(|_| ClientError::Protocol("invalid API stream"))?;
                let Some(data) = event.data.filter(|data| !data.is_empty()) else {
                    continue;
                };
                let message: ServerJsonRpcMessage = serde_json::from_str(&data)
                    .map_err(|_| ClientError::Protocol("invalid API stream message"))?;
                match message {
                    ServerJsonRpcMessage::Response(_) | ServerJsonRpcMessage::Error(_) => {
                        break message;
                    }
                    ServerJsonRpcMessage::Notification(notification) => {
                        if let Some(notified) = notified {
                            notified(notification.notification);
                        }
                    }
                    ServerJsonRpcMessage::Request(_) => {}
                }
            },
            _ => {
                return Err(ClientError::Protocol(
                    "API accepted a call without answering",
                ));
            }
        };
        match message {
            ServerJsonRpcMessage::Response(response) if response.id == id => {
                let ServerResult::CallToolResult(result) = response.result else {
                    return Err(ClientError::Protocol("API answered with a non-tool result"));
                };
                let structured = result
                    .structured_content
                    .ok_or(ClientError::Protocol("API tool result is not structured"))?;
                Ok(if result.is_error == Some(true) {
                    ToolAnswer::Failure(structured)
                } else {
                    ToolAnswer::Success(structured)
                })
            }
            ServerJsonRpcMessage::Error(error) if error.id.as_ref() == Some(&id) => {
                Err(ClientError::Rejected {
                    code: i64::from(error.error.code.0),
                    data: error.error.data,
                })
            }
            _ => Err(ClientError::Protocol("API answer does not match the call")),
        }
    }
}

/// The rejection a tool error carries.
///
/// A rejection the tool reports as an operation failure keeps the code and payload the Router
/// published; any other tool error is the family's typed failure itself.
pub(crate) fn rejection_from_tool_failure(mut failure: Value) -> ClientError {
    if let Some(overload) = crate::admission_overload::admission_overload(&failure) {
        return overload;
    }
    if let Some(fields) = failure.as_object_mut() {
        fields.remove("mcpResult");
        if fields.get("kind").and_then(Value::as_str) == Some("rejected")
            && let Some(code) = fields.get("code").and_then(Value::as_i64)
        {
            let data = fields.remove("data").filter(|data| !data.is_null());
            return ClientError::Rejected { code, data };
        }
    }
    ClientError::Rejected {
        code: OPERATION_FAILED,
        data: Some(failure),
    }
}

/// The HTTP layer refused the request before any tool ran.
pub(crate) const REQUEST_REFUSED: &str = "API refused the request";
/// The Hop 1 bearer gate refused the token before any tool ran.
pub(crate) const BEARER_REFUSED: &str =
    "API refused the session bearer token; re-run `codex-router session admit`";

/// The code under which the Router publishes typed operation failures.
pub(crate) const OPERATION_FAILED: i64 = -32050;

fn transport_failure(
    error: &rmcp::transport::streamable_http_client::StreamableHttpError<
        rmcp::transport::common::unix_socket::UnixSocketError,
    >,
) -> ClientError {
    use rmcp::transport::{
        common::unix_socket::UnixSocketError, streamable_http_client::StreamableHttpError,
    };
    match error {
        StreamableHttpError::Io(source)
        | StreamableHttpError::Client(UnixSocketError::Io(source)) => {
            ClientError::Transport(std::io::Error::new(source.kind(), source.to_string()))
        }
        StreamableHttpError::Client(source) => {
            ClientError::Transport(std::io::Error::other(source.to_string()))
        }
        // rmcp reports a non-2xx answer and an unreadable 2xx body through the same variant.
        // Only a 4xx other than 408 proves the request was refused before any tool ran.
        StreamableHttpError::UnexpectedServerResponse(detail)
            if refused_before_any_tool(detail) =>
        {
            ClientError::Protocol(REQUEST_REFUSED)
        }
        StreamableHttpError::UnexpectedServerResponse(_) => ClientError::Protocol(REPLY_UNREADABLE),
        StreamableHttpError::AuthRequired(_) => ClientError::Protocol(BEARER_REFUSED),
        _ => ClientError::Protocol("API transport failed"),
    }
}

/// The request reached the API, which answered something this client could not read: a
/// server error, a timeout status, or a malformed success. A write may have taken effect.
pub(crate) const REPLY_UNREADABLE: &str = "API reply could not be read";

/// Whether rmcp's `HTTP {status}: {body}` detail names a client-error status that the API
/// answers before any tool runs: any 4xx except 408 Request Timeout.
fn refused_before_any_tool(detail: &str) -> bool {
    detail
        .strip_prefix("HTTP ")
        .and_then(|rest| rest.get(..3))
        .and_then(|code| code.parse::<u16>().ok())
        .is_some_and(|status| (400..=499).contains(&status) && status != 408)
}
