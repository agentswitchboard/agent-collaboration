//! pq-cryptography/DEL-03 V9: the sign-in client used for discovery,
//! enrollment and refresh negotiates `X25519MLKEM768` when the issuer offers
//! it and falls back to `X25519` or, through a HelloRetryRequest,
//! `secp256r1` when it does not.
//!
//! `SignInClient::new_https_fixture` builds the production `http_builder()`
//! with one extra trust root and nothing else. A fresh client serves every
//! peer.

use std::sync::Arc;

use outbound_tls_peer_test_support::{KeyExchangeMatrix, PeerEndpoint, PeerReply};
use router_clock::ManualClock;
use switchboard_machine_enrollment::SignInClient;

const ROUTER_CLIENT: &str = "019a0000-0000-7000-8000-000000000004";

async fn discover(matrix: &KeyExchangeMatrix, endpoint: PeerEndpoint) -> Result<(), String> {
    let issuer = endpoint
        .https_url("/")
        .parse()
        .map_err(|error| format!("{error:?}"))?;
    let client = SignInClient::new_https_fixture(
        issuer,
        Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        matrix.identity().certificate_pem().as_bytes(),
    )
    .map_err(|error| format!("{error:?}"))?;
    // The discovery decoder validates both fields, so a decoded answer means
    // the whole response crossed the TLS connection.
    client
        .discover()
        .await
        .map(|_answer| ())
        .map_err(|error| format!("{error:?}"))
}

#[tokio::test]
async fn sign_in_discovery_completes_against_every_matrix_peer() {
    switchboard_outbound_tls::install_post_quantum_tls_provider().unwrap();
    let matrix = KeyExchangeMatrix::start(
        &[b"h2", b"http/1.1"],
        Arc::new(|_request| {
            PeerReply::json(format!(
                r#"{{"client_id":"{ROUTER_CLIENT}","link_url":"https://central.example/v1/organizations/{{organization_id}}/link"}}"#
            ))
        }),
    )
    .await
    .unwrap();

    let proven = matrix
        .prove_each(|_mode, endpoint| discover(&matrix, endpoint))
        .await
        .unwrap_or_else(|error| panic!("sign-in client: {error}"));

    assert_eq!(proven.len(), 4);
    for case in &proven {
        let paths: Vec<_> = case
            .requests
            .iter()
            .map(|request| request.path_and_query.as_str())
            .collect();
        assert_eq!(paths, ["/.well-known/fleet-login"], "{:?}", case.mode);
    }
}
