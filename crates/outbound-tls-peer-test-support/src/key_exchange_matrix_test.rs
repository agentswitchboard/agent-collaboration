use std::sync::Arc;

use rustls::ClientConfig;
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use super::{KeyExchangeMatrix, MatrixCaseError, PeerEndpoint};
use crate::named_group::SECP256R1;
use crate::{
    ClientHelloSummary, ConnectionObservation, HandshakeExpectationError, HandshakeTranscript,
    LocalTlsPeer, PeerIdentity, PeerKeyExchange, PeerReply, ServerHelloSummary, TlsPeerConfig,
};

async fn p256_matrix_and_client(provider: CryptoProvider) -> (KeyExchangeMatrix, TlsConnector) {
    let identity = PeerIdentity::generate().unwrap();
    let mode = PeerKeyExchange::Secp256r1Only;
    let peer = LocalTlsPeer::start(
        TlsPeerConfig::http1(mode, identity.clone()),
        Arc::new(|_| PeerReply::json("{}")),
    )
    .await
    .unwrap();
    let client = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(identity.root_store().unwrap())
        .with_no_client_auth();
    let matrix = KeyExchangeMatrix {
        identity,
        peers: vec![(mode, peer)],
    };
    (matrix, TlsConnector::from(Arc::new(client)))
}

async fn request_and_close(client: &TlsConnector, endpoint: PeerEndpoint) -> std::io::Result<()> {
    let tcp = TcpStream::connect(endpoint.address()).await?;
    let mut tls = client.connect(endpoint.address().ip().into(), tcp).await?;
    tls.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .await?;
    tls.flush().await?;
    let mut response = Vec::new();
    tls.read_to_end(&mut response).await?;
    if !response.starts_with(b"HTTP/1.1 200 ") {
        return Err(std::io::Error::other("expected HTTP/1.1 200 OK"));
    }
    Ok(())
}

#[tokio::test]
async fn a_reused_client_retries_then_shares_p256_immediately_on_reconnect() {
    let (matrix, client) = p256_matrix_and_client(aws_lc_rs::default_provider()).await;

    let client = &client;
    let proven = matrix
        .prove_each(|_, endpoint| async move {
            request_and_close(client, endpoint).await?;
            request_and_close(client, endpoint).await
        })
        .await
        .unwrap();

    let case = &proven[0];
    assert_eq!(case.requests.len(), 2);
    assert_eq!(case.observations.len(), 2);
    case.observations[0]
        .expect_hello_retry_to(SECP256R1)
        .unwrap();
    case.observations[1]
        .expect_selected_without_retry(SECP256R1)
        .unwrap();
}

#[tokio::test]
async fn a_fresh_client_sharing_p256_immediately_fails_the_matrix() {
    let provider = CryptoProvider {
        kx_groups: vec![aws_lc_rs::kx_group::SECP256R1],
        ..aws_lc_rs::default_provider()
    };
    let (matrix, client) = p256_matrix_and_client(provider).await;

    let result = matrix
        .prove_each(|_, endpoint| request_and_close(&client, endpoint))
        .await;

    assert!(matches!(
        result,
        Err(MatrixCaseError::Handshake {
            mode: PeerKeyExchange::Secp256r1Only,
            index: 0,
            source: HandshakeExpectationError::RetryCount {
                expected: 1,
                observed: 0
            },
        })
    ));
}

#[test]
fn a_later_p256_handshake_missing_the_share_reports_both_failures() {
    let observation = ConnectionObservation {
        negotiated_group: Some(SECP256R1),
        alpn_protocol: None,
        handshake_error: None,
        transcript: HandshakeTranscript {
            client_hellos: vec![ClientHelloSummary {
                key_share_groups: vec![],
                supported_groups: vec![SECP256R1],
            }],
            server_hellos: vec![ServerHelloSummary {
                is_hello_retry_request: false,
                selected_group: Some(SECP256R1),
            }],
        },
    };

    let error = super::check_matrix_handshake(PeerKeyExchange::Secp256r1Only, 1, &observation)
        .unwrap_err()
        .to_string();

    assert!(error.contains("connection 1"), "{error}");
    assert!(
        error.contains("saw 0 HelloRetryRequest messages, expected 1"),
        "{error}"
    );
    assert!(
        error.contains("ClientHello 0 carried no secp256r1 key share"),
        "{error}"
    );
}
