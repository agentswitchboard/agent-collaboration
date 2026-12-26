//! Speaks stateless MCP 2026-07-28 to the Portal over HTTPS, one request per connection.

use base64::{Engine as _, prelude::BASE64_STANDARD};
use futures_util::future::BoxFuture;
use reqwest::{
    Response, StatusCode,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue},
};
use serde_json::{Value, json};

use crate::{
    ConnectorMethod, ConnectorPortal, OutboundClientError, PortalAnswer, PortalExchange,
    PortalRequest, ProgramRequest, ProgressSink,
    outbound_https::{bearer, client, retry_after},
    portal_reply::{EventReader, MESSAGE_LIMIT, PortalMessage, classify},
};

const PROTOCOL_VERSION: &str = "2026-07-28";
/// Each request has a connection of its own, so one id and one progress token serve them all.
const REQUEST_ID: u64 = 1;

pub struct HttpsConnectorPortal {
    http: reqwest::Client,
}

impl HttpsConnectorPortal {
    pub fn new() -> Result<Self, OutboundClientError> {
        Ok(Self { http: client()? })
    }

    /// The same client with one more trusted root.
    #[cfg(any(test, feature = "test-support"))]
    pub fn trusting(certificate_pem: &[u8]) -> Result<Self, OutboundClientError> {
        Ok(Self {
            http: crate::outbound_https::client_trusting(certificate_pem)?,
        })
    }

    async fn send(&self, request: PortalRequest<'_>, progress: &ProgressSink) -> PortalExchange {
        let Some(headers) = headers(&request) else {
            return PortalExchange::NotSent;
        };
        let sent = self
            .http
            .post(request.url.clone())
            .headers(headers)
            .body(body(request.request).to_string())
            .send()
            .await;
        let response = match sent {
            Ok(response) => response,
            Err(error) if error.is_connect() || error.is_builder() => {
                return PortalExchange::NotSent;
            }
            Err(_) => return PortalExchange::AnswerLost,
        };
        match response.status() {
            StatusCode::UNAUTHORIZED => PortalExchange::CallerRefused,
            StatusCode::TOO_MANY_REQUESTS => PortalExchange::Busy {
                retry_after: retry_after(response.headers()),
            },
            status => match read(response, progress).await {
                Some(exchange) => exchange,
                // Neither a redirect nor a refused form reached a tool. A server error can
                // come after the start of one.
                None if status.is_redirection() || status.is_client_error() => {
                    PortalExchange::RequestRefused {
                        status: status.as_u16(),
                    }
                }
                None => PortalExchange::AnswerLost,
            },
        }
    }
}

impl ConnectorPortal for HttpsConnectorPortal {
    fn exchange<'a>(
        &'a self,
        request: PortalRequest<'a>,
        progress: ProgressSink,
    ) -> BoxFuture<'a, PortalExchange> {
        Box::pin(async move { self.send(request, &progress).await })
    }
}

/// The response in the body, if one arrives whole.
async fn read(mut response: Response, progress: &ProgressSink) -> Option<PortalExchange> {
    let id = Value::from(REQUEST_ID);
    let is_event_stream = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("text/event-stream"));
    if !is_event_stream {
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > MESSAGE_LIMIT - body.len() {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        return settled(classify(&body, &id));
    }
    let mut events = EventReader::default();
    while let Some(chunk) = response.chunk().await.ok()? {
        for event in events.push(&chunk).ok()? {
            match classify(&event, &id) {
                // A program that stopped listening drops this future itself.
                PortalMessage::Progress(notification) => {
                    let _listening = progress.send(notification).await;
                }
                message => {
                    if let Some(exchange) = settled(message) {
                        return Some(exchange);
                    }
                }
            }
        }
    }
    None
}

fn settled(message: PortalMessage) -> Option<PortalExchange> {
    match message {
        PortalMessage::Response(response) => Some(PortalExchange::Answered(PortalAnswer(response))),
        PortalMessage::CallerRefused => Some(PortalExchange::CallerRefused),
        PortalMessage::Progress(_) | PortalMessage::Other => None,
    }
}

fn headers(request: &PortalRequest<'_>) -> Option<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, bearer(request.token)?);
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/json, text/event-stream"),
    );
    headers.insert(
        "mcp-protocol-version",
        HeaderValue::from_static(PROTOCOL_VERSION),
    );
    headers.insert(
        "mcp-method",
        HeaderValue::from_static(request.request.method.wire()),
    );
    if let ConnectorMethod::CallTool { name } = &request.request.method {
        headers.insert("mcp-name", HeaderValue::from_str(&header_text(name)).ok()?);
    }
    Some(headers)
}

/// MCP's own form for a name that is no plain header value (SEP-2243).
fn header_text(name: &str) -> String {
    let plain = name.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
        && name.trim() == name
        && !name.starts_with("=?base64?");
    if plain {
        name.to_owned()
    } else {
        format!("=?base64?{}?=", BASE64_STANDARD.encode(name))
    }
}

fn body(request: &ProgramRequest) -> Value {
    let mut params = request.params.clone();
    params.insert(
        "_meta".to_owned(),
        json!({
            "io.modelcontextprotocol/protocolVersion": PROTOCOL_VERSION,
            "io.modelcontextprotocol/clientInfo": {
                "name": "codex-router",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "io.modelcontextprotocol/clientCapabilities": {},
            "progressToken": REQUEST_ID,
        }),
    );
    json!({
        "jsonrpc": "2.0",
        "id": REQUEST_ID,
        "method": request.method.wire(),
        "params": params,
    })
}

#[cfg(test)]
#[path = "https_connector_portal_test.rs"]
mod tests;
