//! The provider owner's process-global behavior. nextest runs every test in its
//! own process, so each one starts with no rustls provider installed.
#![expect(
    clippy::expect_used,
    reason = "peer setup and the exchange must fail at the test that needs them"
)]

mod foreign_provider_preinstalled;
mod key_exchange_preference;
mod repeated_entry;
mod reqwest_first_startup;

use std::sync::Arc;

use outbound_tls_peer_test_support::{
    LocalTlsPeer, PeerIdentity, PeerKeyExchange, PeerReply, TlsPeerConfig,
};

const EXCHANGE_BODY: &str = r#"{"exchange":"completed"}"#;

async fn json_peer(key_exchange: PeerKeyExchange) -> (LocalTlsPeer, PeerIdentity) {
    let identity = PeerIdentity::generate().expect("generate peer identity");
    let peer = LocalTlsPeer::start(
        TlsPeerConfig::http1(key_exchange, identity.clone()),
        Arc::new(|_request| PeerReply::json(EXCHANGE_BODY)),
    )
    .await
    .expect("start peer");
    (peer, identity)
}

fn trusting_client(identity: &PeerIdentity) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .add_root_certificate(
            reqwest::Certificate::from_der(identity.certificate_der()).expect("peer root"),
        )
        .pool_max_idle_per_host(0)
}

async fn exchange(client: &reqwest::Client, peer: &LocalTlsPeer) -> String {
    client
        .get(peer.https_url("/exchange"))
        .send()
        .await
        .expect("send")
        .error_for_status()
        .expect("status")
        .text()
        .await
        .expect("body")
}
