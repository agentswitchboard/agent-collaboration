//! Proof (i): after the owner runs, the process's first TLS use is a reqwest
//! client built without a crate-selected provider, and it connects preferring
//! `X25519MLKEM768`.

use outbound_tls_peer_test_support::PeerKeyExchange;
use outbound_tls_peer_test_support::named_group::X25519_MLKEM768;
use switchboard_outbound_tls::install_post_quantum_tls_provider;

use super::{EXCHANGE_BODY, exchange, json_peer, trusting_client};

#[tokio::test]
async fn a_reqwest_client_built_first_after_the_owner_negotiates_the_hybrid_group() {
    install_post_quantum_tls_provider().expect("owner installs first");
    let (peer, identity) = json_peer(PeerKeyExchange::HybridOnly).await;

    let client = trusting_client(&identity).build().expect("reqwest builds");
    let body = exchange(&client, &peer).await;

    assert_eq!(body, EXCHANGE_BODY);
    let observation = peer.next_observation().await.expect("observation");
    observation
        .expect_selected_without_retry(X25519_MLKEM768)
        .expect("hybrid selected on the first flight");
}

#[test]
fn the_installed_provider_offers_the_hybrid_group_first() {
    install_post_quantum_tls_provider().expect("owner installs first");

    let provider = rustls::crypto::CryptoProvider::get_default().expect("provider installed");
    let groups: Vec<_> = provider
        .kx_groups
        .iter()
        .map(|group| group.name())
        .collect();

    assert_eq!(
        groups,
        [
            rustls::NamedGroup::X25519MLKEM768,
            rustls::NamedGroup::X25519,
            rustls::NamedGroup::secp256r1,
            rustls::NamedGroup::secp384r1,
        ]
    );
    assert!(!provider.fips(), "the provider must not be the FIPS build");
}
