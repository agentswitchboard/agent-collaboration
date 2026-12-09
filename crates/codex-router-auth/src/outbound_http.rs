//! Where every outbound HTTP client in this crate starts.
//!
//! Each constructor keeps its own timeouts and options and calls one of these
//! instead of `reqwest`'s builder directly. Outside this crate's tests they are
//! exactly `reqwest`'s builders, so the installed post-quantum provider and
//! Mozilla's roots govern every connection. In this crate's tests they also
//! trust the one root a test registered, which lets the key-exchange matrix
//! (pq-cryptography/DEL-03 V9) drive each production constructor against a
//! local peer with nothing else changed.

pub(crate) fn async_client_builder() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder();
    #[cfg(test)]
    let builder = match test_trust::registered_root() {
        Some(root) => builder.add_root_certificate(root),
        None => builder,
    };
    builder
}

pub(crate) fn blocking_client_builder() -> reqwest::blocking::ClientBuilder {
    let builder = reqwest::blocking::Client::builder();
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
}

#[cfg(test)]
#[path = "outbound_http_tls_matrix_test.rs"]
mod tls_matrix_tests;
