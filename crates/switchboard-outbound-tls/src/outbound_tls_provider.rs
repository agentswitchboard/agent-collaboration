//! The single owner of this process's rustls `CryptoProvider`.
//!
//! Each native entrypoint calls [`install_post_quantum_tls_provider`] first, before
//! telemetry, worker threads, an async runtime or any client exists. The first
//! call installs aws-lc-rs's default provider exactly once and remembers the
//! outcome; every later call (a second entrypoint in the same process) returns
//! that same outcome.
//!
//! If another provider was installed before the first call, this owner did not
//! install it, so the call fails with [`PreinstalledProviderConflict`] and the
//! entrypoint refuses to start. There is no sniffing of the installed provider's
//! groups or suites: only a provider this owner installed is accepted.

use std::sync::OnceLock;

static INSTALLED: OnceLock<Result<(), PreinstalledProviderConflict>> = OnceLock::new();

/// Installs aws-lc-rs (preferring `X25519MLKEM768`) as the process-wide rustls
/// provider, once.
///
/// # Errors
///
/// Returns [`PreinstalledProviderConflict`] when a different provider was already
/// installed when this owner first ran; every later call returns the same error.
pub fn install_post_quantum_tls_provider() -> Result<(), PreinstalledProviderConflict> {
    *INSTALLED.get_or_init(|| {
        rustls::crypto::aws_lc_rs::default_provider()
            .install_default()
            .map_err(|_already_installed| PreinstalledProviderConflict)
    })
}

/// A rustls crypto provider was installed before this process's outbound TLS
/// owner ran, so outbound TLS would not be guaranteed to prefer `X25519MLKEM768`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "a TLS crypto provider was installed before the post-quantum TLS owner ran; refusing to start"
)]
pub struct PreinstalledProviderConflict;
