//! Proof (iii): a provider installed before the owner runs is refused, even one
//! that offers the same hybrid group.
//!
//! This file is the one place outside `src/outbound_tls_provider.rs` allowed to
//! call `install_default`; it is reachable only from this integration target.

use std::sync::Arc;

use rustls::crypto::{CryptoProvider, aws_lc_rs};
use switchboard_outbound_tls::{PreinstalledProviderConflict, install_post_quantum_tls_provider};

fn foreign_provider_sharing_the_hybrid_group() -> CryptoProvider {
    CryptoProvider {
        cipher_suites: vec![aws_lc_rs::cipher_suite::TLS13_AES_256_GCM_SHA384],
        ..aws_lc_rs::default_provider()
    }
}

#[test]
fn the_owner_refuses_a_provider_it_did_not_install_and_keeps_refusing() {
    foreign_provider_sharing_the_hybrid_group()
        .install_default()
        .expect("the foreign provider installs first");
    let foreign = CryptoProvider::get_default().expect("installed").clone();

    let first = install_post_quantum_tls_provider();
    let second = install_post_quantum_tls_provider();

    assert_eq!(first, Err(PreinstalledProviderConflict));
    assert_eq!(second, Err(PreinstalledProviderConflict));
    let still_installed = CryptoProvider::get_default().expect("installed").clone();
    assert!(
        Arc::ptr_eq(&foreign, &still_installed),
        "the owner must not replace a provider it refused"
    );
    assert_eq!(
        PreinstalledProviderConflict.to_string(),
        "a TLS crypto provider was installed before the post-quantum TLS owner ran; refusing to start"
    );
}
