//! The installed provider's group order decides what a both-capable server
//! selects, and the HelloRetryRequest witness fails when no retry happened.

use std::sync::Arc;

use outbound_tls_peer_test_support::named_group::{SECP256R1, X25519, X25519_MLKEM768};
use outbound_tls_peer_test_support::{HandshakeExpectationError, PeerKeyExchange};
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use switchboard_outbound_tls::install_post_quantum_tls_provider;

use super::{EXCHANGE_BODY, exchange, json_peer, trusting_client};

#[tokio::test]
async fn a_server_that_accepts_both_selects_the_hybrid_group_in_production_order() {
    install_post_quantum_tls_provider().expect("owner installs first");
    let (peer, identity) = json_peer(PeerKeyExchange::HybridOrX25519).await;
    let client = trusting_client(&identity).build().expect("reqwest builds");

    assert_eq!(exchange(&client, &peer).await, EXCHANGE_BODY);

    let observation = peer.next_observation().await.expect("observation");
    observation
        .expect_selected_without_retry(X25519_MLKEM768)
        .expect("production order leads with the hybrid group");
}

/// Sensitivity witness for the row above: a client that orders `X25519` first
/// reaches the same server and gets `X25519`, which the preference assertion
/// rejects.
#[tokio::test]
async fn a_client_ordering_x25519_first_gets_x25519_and_fails_the_preference_check() {
    install_post_quantum_tls_provider().expect("owner installs first");
    let (peer, identity) = json_peer(PeerKeyExchange::HybridOrX25519).await;
    let classical_first = CryptoProvider {
        kx_groups: vec![
            aws_lc_rs::kx_group::X25519,
            aws_lc_rs::kx_group::X25519MLKEM768,
            aws_lc_rs::kx_group::SECP256R1,
        ],
        ..aws_lc_rs::default_provider()
    };
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(classical_first))
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_root_certificates(identity.root_store().expect("root store"))
        .with_no_client_auth();
    let client = reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .pool_max_idle_per_host(0)
        .build()
        .expect("reqwest builds");

    assert_eq!(exchange(&client, &peer).await, EXCHANGE_BODY);

    let observation = peer.next_observation().await.expect("observation");
    observation
        .expect_selected_without_retry(X25519)
        .expect("the reordered client selects X25519");
    assert_eq!(
        observation.expect_selected_without_retry(X25519_MLKEM768),
        Err(HandshakeExpectationError::WrongGroup {
            expected: X25519_MLKEM768,
            observed: Some(X25519),
        })
    );
}

#[tokio::test]
async fn a_p256_only_server_is_reached_through_one_retry_on_one_connection() {
    install_post_quantum_tls_provider().expect("owner installs first");
    let (peer, identity) = json_peer(PeerKeyExchange::Secp256r1Only).await;
    let client = trusting_client(&identity).build().expect("fresh client");

    assert_eq!(exchange(&client, &peer).await, EXCHANGE_BODY);

    let observation = peer.next_observation().await.expect("observation");
    observation
        .expect_hello_retry_to(SECP256R1)
        .expect("fresh client state retries to P-256");
}

/// Negative control for the retry witness: the same client reconnects, its
/// cached key-exchange hint puts a P-256 share in the first flight, and the
/// second full handshake (the peer issues no tickets) succeeds with no retry.
/// The retry witness must fail on that successful connection.
#[tokio::test]
async fn reused_client_state_skips_the_retry_and_the_retry_witness_rejects_it() {
    install_post_quantum_tls_provider().expect("owner installs first");
    let (peer, identity) = json_peer(PeerKeyExchange::Secp256r1Only).await;
    let client = trusting_client(&identity).build().expect("one client");

    assert_eq!(exchange(&client, &peer).await, EXCHANGE_BODY);
    let first = peer.next_observation().await.expect("first observation");
    assert_eq!(exchange(&client, &peer).await, EXCHANGE_BODY);
    let second = peer.next_observation().await.expect("second observation");

    first
        .expect_hello_retry_to(SECP256R1)
        .expect("the first connection retried");
    second
        .expect_selected_without_retry(SECP256R1)
        .expect("the second connection shared P-256 at once and completed");
    assert_eq!(
        second.expect_hello_retry_to(SECP256R1),
        Err(HandshakeExpectationError::RetryCount {
            expected: 1,
            observed: 0,
        })
    );
}
