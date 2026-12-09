//! Proof (ii): a second entrypoint in the same process succeeds because this
//! owner installed the provider, and the provider is not replaced.

use std::sync::Arc;

use switchboard_outbound_tls::install_post_quantum_tls_provider;

#[test]
fn a_second_call_returns_the_first_success_and_keeps_the_same_provider() {
    install_post_quantum_tls_provider().expect("first entrypoint");
    let first = rustls::crypto::CryptoProvider::get_default()
        .expect("installed")
        .clone();

    install_post_quantum_tls_provider().expect("second entrypoint");
    let second = rustls::crypto::CryptoProvider::get_default()
        .expect("installed")
        .clone();

    assert!(Arc::ptr_eq(&first, &second), "the provider was replaced");
}
