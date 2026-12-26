//! Local TLS 1.3 peers for proving that native outbound dialers negotiate
//! `X25519MLKEM768` when offered, and fall back to `X25519` or (through a
//! HelloRetryRequest) `secp256r1` when not.
//!
//! Each peer records the raw bytes of every accepted handshake, so a test can
//! assert on the wire what the client offered first, whether the server asked
//! it to retry, and what was finally selected on that same connection.
//!
//! Test-only: this crate appears only in `[dev-dependencies]`.

mod handshake_records;
mod key_exchange_matrix;
mod peer_application;
mod peer_identity;
mod peer_key_exchange;
mod recording_stream;
mod tls_peer;

pub use handshake_records::{
    ClientHelloSummary, HELLO_RETRY_REQUEST_RANDOM, HandshakeTranscript, ServerHelloSummary,
};
pub use key_exchange_matrix::{
    KeyExchangeMatrix, MATRIX_MODES, MatrixCaseError, PeerEndpoint, ProvenCase,
};
pub use peer_application::{PeerApplication, PeerEventStream, PeerReply, PeerRequest};
pub use peer_identity::PeerIdentity;
pub use peer_key_exchange::PeerKeyExchange;
pub use tls_peer::{
    ConnectionObservation, HandshakeExpectationError, LocalTlsPeer, TlsPeerConfig, TlsPeerError,
};

/// IANA code points of the key exchange groups these peers speak.
pub mod named_group {
    pub use rustls::NamedGroup;

    /// `X25519MLKEM768` (0x11EC).
    pub const X25519_MLKEM768: NamedGroup = NamedGroup::X25519MLKEM768;
    /// `X25519` (0x001D).
    pub const X25519: NamedGroup = NamedGroup::X25519;
    /// `secp256r1` (0x0017).
    pub const SECP256R1: NamedGroup = NamedGroup::secp256r1;
}
