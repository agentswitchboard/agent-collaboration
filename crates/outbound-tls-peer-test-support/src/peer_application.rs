//! The application a local peer runs once TLS is up: HTTP/1.1 or HTTP/2
//! responses (SSE included), or a WebSocket that echoes every message.

use std::convert::Infallible;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use futures_util::{SinkExt as _, StreamExt as _};
use http::{HeaderMap, Method, Request, Response, StatusCode, Version};
use http_body_util::{BodyExt as _, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Frame, Incoming};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::mpsc;

type PeerBody = UnsyncBoxBody<Bytes, Infallible>;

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
    /// A `text/event-stream` body the test writes piece by piece.
    EventStream(PeerEventStream),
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

    /// A `200 OK` event stream and its writer. Dropping the writer ends the body; the writer is
    /// closed once the client has closed its request.
    #[must_use]
    pub fn event_stream() -> (mpsc::UnboundedSender<Bytes>, Self) {
        let (writer, body) = mpsc::unbounded_channel();
        let stream = PeerEventStream(Arc::new(Mutex::new(Some(body))));
        (writer, Self::EventStream(stream))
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

/// The unwritten rest of a body. Only the first clone that answers a request sends it.
#[derive(Clone, Debug)]
pub struct PeerEventStream(Arc<Mutex<Option<mpsc::UnboundedReceiver<Bytes>>>>);

/// Decides each reply. Called once per request, on the peer's task.
pub type PeerApplication = Arc<dyn Fn(&PeerRequest) -> PeerReply + Send + Sync>;

pub(crate) async fn answer_request(
    mut request: Request<Incoming>,
    application: PeerApplication,
    requests: mpsc::UnboundedSender<PeerRequest>,
) -> Result<Response<PeerBody>, Infallible> {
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
            reply @ (PeerReply::Http { .. } | PeerReply::EventStream(_)) => http_response(reply),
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
        reply @ (PeerReply::Http { .. } | PeerReply::EventStream(_)) => http_response(reply),
    })
}

fn upgrade_to_echo(
    request: &mut Request<Incoming>,
    subprotocol: Option<&'static str>,
) -> Response<PeerBody> {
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
            response.map(|body| body.boxed_unsync())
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

fn http_response(reply: PeerReply) -> Response<PeerBody> {
    let (status, headers, body) = match reply {
        PeerReply::Http {
            status,
            headers,
            body,
        } => (status, headers, Full::new(body).boxed_unsync()),
        PeerReply::EventStream(PeerEventStream(unwritten)) => {
            let Some(mut unwritten) = unwritten.lock().ok().and_then(|mut body| body.take()) else {
                return status_only(StatusCode::INTERNAL_SERVER_ERROR);
            };
            let pieces = futures_util::stream::poll_fn(move |context| {
                unwritten
                    .poll_recv(context)
                    .map(|piece| piece.map(|piece| Ok(Frame::data(piece))))
            });
            (
                StatusCode::OK,
                vec![("content-type", "text/event-stream".to_owned())],
                StreamBody::new(pieces).boxed_unsync(),
            )
        }
        PeerReply::WebSocketEcho | PeerReply::WebSocketEchoSelecting { .. } => {
            return status_only(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    builder
        .body(body)
        .unwrap_or_else(|_invalid_header| status_only(StatusCode::INTERNAL_SERVER_ERROR))
}

fn status_only(status: StatusCode) -> Response<PeerBody> {
    let mut response = Response::new(Full::new(Bytes::new()).boxed_unsync());
    *response.status_mut() = status;
    response
}
