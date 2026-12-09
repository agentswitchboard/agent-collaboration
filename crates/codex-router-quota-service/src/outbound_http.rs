//! Where every outbound HTTP client in this crate starts.
//!
//! Each constructor keeps its own timeouts and options and calls
//! [`client_builder`] instead of `reqwest`'s builder directly. Outside this
//! crate's tests it is exactly `reqwest::Client::builder()`, so the installed
//! post-quantum provider and Mozilla's roots govern every connection. In this
//! crate's tests it also trusts the one root a test registered, which lets the
//! key-exchange matrix (pq-cryptography/DEL-03 V9) drive each production
//! constructor against a local peer with nothing else changed.

pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder();
    #[cfg(test)]
    let builder = match test_trust::registered_root() {
        Some(root) => builder.add_root_certificate(root),
        None => builder,
    };
    builder
}

#[cfg(test)]
pub(crate) mod test_trust {
    use std::sync::Mutex;

    static REGISTERED_ROOT: Mutex<Option<reqwest::Certificate>> = Mutex::new(None);

    /// Every client this crate builds from now on, in this test process, also
    /// trusts `root`.
    pub(crate) fn register_root(root: reqwest::Certificate) {
        *REGISTERED_ROOT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(root);
    }

    pub(super) fn registered_root() -> Option<reqwest::Certificate> {
        REGISTERED_ROOT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Installs the provider every process entry installs first, starts the
    /// four key-exchange peers answering with `application`, and trusts them.
    pub(crate) async fn trusted_matrix(
        application: outbound_tls_peer_test_support::PeerApplication,
    ) -> outbound_tls_peer_test_support::KeyExchangeMatrix {
        switchboard_outbound_tls::install_post_quantum_tls_provider()
            .expect("post-quantum provider installs");
        let matrix = outbound_tls_peer_test_support::KeyExchangeMatrix::start(
            &[b"h2", b"http/1.1"],
            application,
        )
        .await
        .expect("matrix peers start");
        register_root(
            reqwest::Certificate::from_der(matrix.identity().certificate_der())
                .expect("matrix root parses"),
        );
        matrix
    }
}
