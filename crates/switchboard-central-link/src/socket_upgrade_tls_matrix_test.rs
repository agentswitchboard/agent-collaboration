//! pq-cryptography/DEL-03 V9: the Machine Link dial (hyper-rustls, then the
//! HTTP/1.1 WebSocket upgrade) negotiates `X25519MLKEM768` when Central offers
//! it and falls back to `X25519` or, through a HelloRetryRequest, `secp256r1`.
//!
//! The dial is the production one with only its trust anchors replaced; every
//! peer gets a fresh dial, so no key-share hint carries over.

use std::sync::Arc;

use central_link_protocol::MachineTokenText;
use futures_util::{SinkExt as _, StreamExt as _};
use outbound_tls_peer_test_support::{KeyExchangeMatrix, PeerEndpoint, PeerReply};
use tokio_tungstenite::tungstenite::Message;

use super::super::DialAddress;
use crate::wire_write_fence::default_http_connector;

async fn upgrade_and_exchange_one_frame(
    matrix: &KeyExchangeMatrix,
    endpoint: PeerEndpoint,
) -> Result<(), String> {
    let address =
        DialAddress::secure(&endpoint.wss_url("/link")).map_err(|error| format!("{error:?}"))?;
    let token = MachineTokenText::try_from("matrix-machine-token".to_owned())
        .map_err(|error| format!("{error:?}"))?;
    let clock = Arc::new(router_clock::ManualClock::new(
        "2030-01-01T00:00:00Z"
            .parse()
            .map_err(|error| format!("{error:?}"))?,
    ));
    let roots = matrix
        .identity()
        .root_store()
        .map_err(|error| error.to_string())?;
    let (mut socket, _fence) = address
        .dial_trusting_only(&token, clock, &default_http_connector, roots)
        .await
        .map_err(|error| format!("{error:?}"))?;
    let frame = Message::text(r#"{"lane":"matrix"}"#);
    socket
        .send(frame.clone())
        .await
        .map_err(|error| error.to_string())?;
    match socket.next().await {
        Some(Ok(echoed)) if echoed == frame => {}
        other => return Err(format!("expected the echo, got {other:?}")),
    }
    socket.close(None).await.map_err(|error| error.to_string())
}

#[tokio::test]
async fn machine_link_dial_upgrades_and_exchanges_a_frame_with_every_matrix_peer() {
    switchboard_outbound_tls::install_post_quantum_tls_provider()
        .expect("post-quantum provider installs");
    let matrix = KeyExchangeMatrix::start(
        &[b"http/1.1"],
        Arc::new(|_request| PeerReply::WebSocketEcho),
    )
    .await
    .expect("matrix peers start");

    let proven = matrix
        .prove_each(|_mode, endpoint| upgrade_and_exchange_one_frame(&matrix, endpoint))
        .await
        .unwrap_or_else(|error| panic!("machine link dial: {error}"));

    assert_eq!(proven.len(), 4);
    for case in &proven {
        assert_eq!(case.requests.len(), 1, "{:?}", case.mode);
        let upgrade = &case.requests[0];
        assert_eq!(upgrade.path_and_query, "/link");
        assert_eq!(upgrade.version, hyper::Version::HTTP_11);
        assert_eq!(
            upgrade
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer matrix-machine-token"),
        );
    }
}
