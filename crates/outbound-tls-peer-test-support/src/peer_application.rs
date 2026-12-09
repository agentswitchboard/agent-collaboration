//! The application a local peer runs once TLS is up: HTTP/1.1 or HTTP/2
//! responses (SSE included), or a WebSocket that echoes every message.

use std::convert::Infallible;
use std::sync::Arc;

use bytes::Bytes;
use futures_util::{SinkExt as _, StreamExt as _};
use http::{HeaderMap, Method, Request, Response, StatusCode, Version};
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::mpsc;

/// One request the peer received, with its whole body.
#[derive(Clone, Debug)]
pub struct PeerRequest {
    /// Request method.
    pub method: Method,
    /// Path and query.
    pub path_and_query: String,
    /// HTTP version the request arrived on.
    pub version: Version,
    /// Request headers.
    pub headers: HeaderMap,
    /// Request body (empty for a WebSocket upgrade).
    pub body: Bytes,
}

/// How the peer answers one request.
#[derive(Clone, Debug)]
pub enum PeerReply {
    /// An ordinary response.
    Http {
        /// Status code.
        status: StatusCode,
        /// `(name, value)` headers.
        headers: Vec<(&'static str, String)>,
        /// Response body; an SSE stream is its whole `text/event-stream` body.
        body: Bytes,
    },
    /// Accept the WebSocket upgrade and echo every data message back.
    WebSocketEcho,
    /// [`PeerReply::WebSocketEcho`], selecting `subprotocol` in the upgrade
    /// response, as a server that speaks a named WebSocket protocol does.
    WebSocketEchoSelecting {
        /// The `Sec-WebSocket-Protocol` value the 101 carries.
        subprotocol: &'static str,
    },
}

impl PeerReply {
    /// A `200 OK` with `content-type: application/json`.
    #[must_use]
    pub fn json(body: impl Into<Bytes>) -> Self {
        Self::Http {
            status: StatusCode::OK,
            headers: vec![("content-type", "application/json".to_owned())],
            body: body.into(),
        }
    }

    /// An empty `200 OK` carrying `content-type`.
    #[must_use]
    pub fn empty_ok(content_type: &str) -> Self {
        Self::Http {
            status: StatusCode::OK,
            headers: vec![("content-type", content_type.to_owned())],
            body: Bytes::new(),
        }
    }

    /// A `200 OK` with `content-type: text/event-stream`.
    #[must_use]
    pub fn server_sent_events(body: impl Into<Bytes>) -> Self {
        Self::Http {
            status: StatusCode::OK,
            headers: vec![("content-type", "text/event-stream".to_owned())],
            body: body.into(),
        }
    }
}

/// Decides each reply. Called once per request, on the peer's task.
pub type PeerApplication = Arc<dyn Fn(&PeerRequest) -> PeerReply + Send + Sync>;

pub(crate) async fn answer_request(
    mut request: Request<Incoming>,
    application: PeerApplication,
    requests: mpsc::UnboundedSender<PeerRequest>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let summary_head = PeerRequest {
        method: request.method().clone(),
        path_and_query: request
            .uri()
            .path_and_query()
            .map_or_else(|| "/".to_owned(), ToString::to_string),
        version: request.version(),
        headers: request.headers().clone(),
        body: Bytes::new(),
    };
    if hyper_tungstenite::is_upgrade_request(&request) {
        let _receiver_gone = requests.send(summary_head.clone());
        return Ok(match application(&summary_head) {
            PeerReply::WebSocketEcho => upgrade_to_echo(&mut request, None),
            PeerReply::WebSocketEchoSelecting { subprotocol } => {
                upgrade_to_echo(&mut request, Some(subprotocol))
            }
            reply @ PeerReply::Http { .. } => http_response(reply),
        });
    }
    let body = request
        .into_body()
        .collect()
        .await
        .map(http_body_util::Collected::to_bytes)
        .unwrap_or_default();
    let summary = PeerRequest {
        body,
        ..summary_head
    };
    let _receiver_gone = requests.send(summary.clone());
    Ok(match application(&summary) {
        PeerReply::WebSocketEcho | PeerReply::WebSocketEchoSelecting { .. } => {
            status_only(StatusCode::UPGRADE_REQUIRED)
        }
        reply @ PeerReply::Http { .. } => http_response(reply),
    })
}

fn upgrade_to_echo(
    request: &mut Request<Incoming>,
    subprotocol: Option<&'static str>,
) -> Response<Full<Bytes>> {
    match hyper_tungstenite::upgrade(request, None) {
        Ok((mut response, websocket)) => {
            tokio::spawn(async move {
                if let Ok(stream) = websocket.await {
                    echo_messages(stream).await;
                }
            });
            if let Some(subprotocol) = subprotocol {
                response.headers_mut().insert(
                    http::header::SEC_WEBSOCKET_PROTOCOL,
                    http::HeaderValue::from_static(subprotocol),
                );
            }
            response
        }
        Err(_not_a_websocket) => status_only(StatusCode::BAD_REQUEST),
    }
}

async fn echo_messages(mut stream: hyper_tungstenite::HyperWebsocketStream) {
    while let Some(Ok(message)) = stream.next().await {
        if message.is_close() {
            let _closing = stream.close(None).await;
            break;
        }
        if (message.is_text() || message.is_binary()) && stream.send(message).await.is_err() {
            break;
        }
    }
    // Shut the upgraded TLS stream down so the peer sends TLS close_notify on every
    // exit path; dropping it closes TCP without one, and a client still reading
    // then sees "peer closed connection without sending TLS close_notify".
    let _shutdown = stream.get_mut().shutdown().await;
}

fn http_response(reply: PeerReply) -> Response<Full<Bytes>> {
    let PeerReply::Http {
        status,
        headers,
        body,
    } = reply
    else {
        return status_only(StatusCode::INTERNAL_SERVER_ERROR);
    };
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    builder
        .body(Full::new(body))
        .unwrap_or_else(|_invalid_header| status_only(StatusCode::INTERNAL_SERVER_ERROR))
}

fn status_only(status: StatusCode) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = status;
    response
}
