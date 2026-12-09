//! pq-cryptography/DEL-03 V9: the proxy's two outbound TLS dialers, the hyper
//! HTTP/SSE upstream transport and the WebSocket tunnel's upstream dial,
//! negotiate `X25519MLKEM768` when a peer offers it and fall back to `X25519`
//! or, through a HelloRetryRequest, `secp256r1` when it does not.
//!
//! Each dialer is the production one; only its trust anchors are replaced, by
//! the crate-private `trusting_only*` seams. A fresh dialer is built for every
//! peer, so no key-share hint carries over from one mode to the next.

use super::*;

use http_body_util::BodyExt as _;
use outbound_tls_peer_test_support::{KeyExchangeMatrix, PeerEndpoint, PeerReply};

use crate::http_sse::AsyncHttpBodyError;
use crate::http_sse::AsyncStreamingUpstreamHttpTransport;
use crate::http_sse::StreamingUpstreamHttpRequest;
use crate::upstream::HyperHttpUpstreamTransport;

const SSE_BODY: &str = "event: response.output_text.delta\ndata: {\"delta\":\"pq\"}\n\nevent: response.completed\ndata: {\"id\":\"resp_matrix\"}\n\n";

fn install_provider() {
    if let Err(error) = switchboard_outbound_tls::install_post_quantum_tls_provider() {
        panic!("post-quantum provider should install: {error}");
    }
}

fn sse_application() -> outbound_tls_peer_test_support::PeerApplication {
    Arc::new(|_request| PeerReply::server_sent_events(SSE_BODY))
}

async fn stream_one_sse_response(
    matrix: &KeyExchangeMatrix,
    endpoint: PeerEndpoint,
) -> Result<(), String> {
    let base =
        UpstreamEndpoint::new(endpoint.https_url("/v1")).map_err(|error| error.to_string())?;
    let roots = matrix
        .identity()
        .root_store()
        .map_err(|error| error.to_string())?;
    let upstream = HyperHttpUpstreamTransport::trusting_only(base, roots);
    let request = StreamingUpstreamHttpRequest::new_for_test(
        Method::Post,
        "/v1/responses".to_owned(),
        RouteKind::Responses,
        HeaderCollection::new(vec![
            Header::new("Authorization", "Bearer selected-upstream-token"),
            Header::new("Content-Type", "application/json"),
        ]),
        http_body_util::Full::new(Bytes::from_static(br#"{"type":"response.create"}"#))
            .map_err(|never| -> AsyncHttpBodyError { match never {} })
            .boxed(),
    );
    let response = upstream
        .send_streaming(request)
        .await
        .map_err(|error| error.to_string())?;
    let (status, headers, body) = response.into_parts();
    let body = body
        .collect()
        .await
        .map_err(|error| error.to_string())?
        .to_bytes();
    if status != 200 || headers.value("content-type") != Some("text/event-stream") {
        return Err(format!("unexpected response {status} {headers:?}"));
    }
    if body.as_ref() != SSE_BODY.as_bytes() {
        return Err(format!(
            "SSE body changed: {}",
            String::from_utf8_lossy(&body)
        ));
    }
    Ok(())
}

async fn prove_http_upstream(
    alpn: &[&[u8]],
    expected_alpn: &[u8],
    expected_version: http::Version,
) {
    install_provider();
    let matrix = match KeyExchangeMatrix::start(alpn, sse_application()).await {
        Ok(matrix) => matrix,
        Err(error) => panic!("matrix peers should start: {error}"),
    };
    let proven = match matrix
        .prove_each(|_mode, endpoint| stream_one_sse_response(&matrix, endpoint))
        .await
    {
        Ok(proven) => proven,
        Err(error) => panic!("hyper upstream transport: {error}"),
    };

    assert_eq!(proven.len(), 4);
    for case in &proven {
        for observation in &case.observations {
            assert_eq!(
                observation.alpn_protocol.as_deref(),
                Some(expected_alpn),
                "{:?}",
                case.mode
            );
        }
        for request in &case.requests {
            assert_eq!(request.version, expected_version, "{:?}", case.mode);
            assert_eq!(request.method, http::Method::POST);
            assert_eq!(request.path_and_query, "/v1/responses");
            assert_eq!(request.body.as_ref(), br#"{"type":"response.create"}"#);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hyper_upstream_streams_sse_over_http1_from_every_matrix_peer() {
    prove_http_upstream(&[b"http/1.1"], b"http/1.1", http::Version::HTTP_11).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hyper_upstream_streams_sse_over_http2_from_every_matrix_peer() {
    prove_http_upstream(&[b"h2", b"http/1.1"], b"h2", http::Version::HTTP_2).await;
}

async fn tunnel_two_frames_through_upstream(
    matrix: &KeyExchangeMatrix,
    endpoint: PeerEndpoint,
) -> Result<(), String> {
    let roots = matrix
        .identity()
        .root_store()
        .map_err(|error| error.to_string())?;
    let local_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|error| error.to_string())?;
    let local_address = local_listener
        .local_addr()
        .map_err(|error| error.to_string())?;
    let auth_gate = local_auth_gate();
    let selector = RecordingAsyncSelector::default();
    let resolver = RecordingAsyncProviderCredentialResolver::new("selected-upstream-token");
    let protocol_router = WebSocketProtocolRouter::new();
    let tunnel = AsyncWebSocketTunnel::new(&auth_gate, &selector, &resolver, &protocol_router)
        .with_affinity_secret_provider(&TEST_AFFINITY_SECRET_PROVIDER)
        .trusting_only_upstream(roots);
    let upstream_url = endpoint.wss_url("/v1/responses");
    let server_future = async {
        let (stream, _peer) = local_listener
            .accept()
            .await
            .map_err(|error| error.to_string())?;
        let local_websocket = tokio_tungstenite::accept_async(stream)
            .await
            .map_err(|error| error.to_string())?;
        let handshake = WebSocketHandshakeRequest::new()
            .with_header(Header::new("Authorization", "Bearer current-token"));
        tunnel
            .handle_upgraded_connection(local_websocket, handshake, &upstream_url)
            .await
            .map_err(|error| error.to_string())
    };
    let client_future = async {
        let (mut client, _response) =
            tokio_tungstenite::connect_async(format!("ws://{local_address}/v1/responses"))
                .await
                .map_err(|error| error.to_string())?;
        for turn in [1, 2] {
            let frame = Message::text(format!(r#"{{"type":"response.create","turn":{turn}}}"#));
            client
                .send(frame.clone())
                .await
                .map_err(|error| error.to_string())?;
            match client.next().await {
                Some(Ok(echoed)) if echoed == frame => {}
                other => return Err(format!("turn {turn}: expected the echo, got {other:?}")),
            }
        }
        client.close(None).await.map_err(|error| error.to_string())
    };
    let (server_result, client_result) = tokio::join!(server_future, client_future);
    client_result?;
    server_result
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn websocket_tunnel_upstream_exchanges_frames_with_every_matrix_peer() {
    install_provider();
    let matrix = match KeyExchangeMatrix::start(
        &[b"http/1.1"],
        Arc::new(|_request| PeerReply::WebSocketEcho),
    )
    .await
    {
        Ok(matrix) => matrix,
        Err(error) => panic!("matrix peers should start: {error}"),
    };
    let proven = match matrix
        .prove_each(|_mode, endpoint| {
            Box::pin(tunnel_two_frames_through_upstream(&matrix, endpoint))
        })
        .await
    {
        Ok(proven) => proven,
        Err(error) => panic!("websocket tunnel upstream: {error}"),
    };

    assert_eq!(proven.len(), 4);
    for case in &proven {
        assert_eq!(case.requests.len(), 1, "{:?}", case.mode);
        let upgrade = &case.requests[0];
        assert_eq!(upgrade.path_and_query, "/v1/responses");
        assert_eq!(
            upgrade
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer selected-upstream-token"),
        );
    }
}
