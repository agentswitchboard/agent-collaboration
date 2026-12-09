//! Outbound TLS for native Switchboard processes.
//!
//! Every native outbound TLS client (reqwest, hyper-rustls, tokio-tungstenite) uses
//! the process-wide rustls crypto provider. This crate is that provider's only
//! installer: aws-lc-rs with `prefer-post-quantum`, so `X25519MLKEM768` leads and
//! classical `X25519` / `secp256r1` stay reachable through HelloRetryRequest.
//!
//! It is native-only and never part of a Worker (`wasm32`) graph.

pub mod outbound_tls_provider;

pub use outbound_tls_provider::{PreinstalledProviderConflict, install_post_quantum_tls_provider};
